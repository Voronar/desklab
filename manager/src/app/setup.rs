//! The assistant: leads a new VM from its installer to an accelerated desktop. The service
//! remembers the step, so this can be closed at any time. Nobody tells us yet what happens in
//! the guest, so the user says when a step is done.
use super::*;
use desklab_api::{Change, Setup};
use gpui_kit::component::stepper::{Stepper, StepperItem};

/// What a button of the assistant does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Go {
    Start { safe: bool },
    /// Shut it down first.
    Restart { safe: bool },
    Step(Option<Setup>),
    /// The system is on the disk: the installer isn't needed any more.
    Installed,
    /// It has no picture: once more in safe mode.
    Back,
    Settings,
}

type Button_ = (&'static str, &'static str, Go);

/// What to say at this step, and the buttons: the first is the one to press.
pub(super) fn advice(step: Setup, vm: &Vm) -> (Vec<String>, Vec<Button_>) {
    let say = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let wrong = |what: &str| (vec![format!("{what} needs safe mode, because the GPU doesn't work in it yet.")],
                              vec![("go-safe", "Restart in safe mode", Go::Restart { safe: true })]);
    match (step, vm.state) {
        (_, State::Starting | State::Stopping | State::Saving) => (say(&["One moment."]), vec![]),
        (Setup::Install, State::Off) => match &vm.settings.iso {
            Some(iso) => {
                let file = iso.rsplit('/').next().unwrap_or(iso);
                (vec![format!("This starts {file} in safe mode, in a window of its own. Install the system there as on any computer.")],
                 vec![("go-start", "Start the installer", Go::Start { safe: true }), ("go-done", "It is installed already", Go::Installed)])
            }
            None => (say(&["There is no installer in its CD drive."]),
                     vec![("go-settings", "Choose an installer", Go::Settings), ("go-done", "It is installed already", Go::Installed)]),
        },
        (Setup::Install, _) if vm.safe => (
            say(&["Install the system in its window. Leave its disk unencrypted: with acceleration, the question for the password may not show.",
                  "When the installer is done, let it restart. Then log in to the new system."]),
            vec![("go-done", "The system is installed", Go::Installed)]),
        (Setup::Install, _) => wrong("The installer"),
        (Setup::Tools, State::Off) => (
            say(&["The guest tools let the system use your graphics card. They are installed from inside it, in safe mode."]),
            vec![("go-start", "Start in safe mode", Go::Start { safe: true })]),
        (Setup::Tools, _) if vm.safe => (
            say(&["1. Log in, and open the disk named DESKLAB in its file manager.",
                  "2. Right-click in that folder, open a terminal, and run: sudo bash install",
                  "3. Wait until it says that it is done. It needs the internet, and takes a minute or two."]),
            vec![("go-done", "The guest tools are installed", Go::Step(Some(Setup::Accelerate)))]),
        (Setup::Tools, _) => wrong("Installing the guest tools"),
        (Setup::Accelerate, State::Off) => (
            say(&["Everything is installed. Now see whether its desktop comes up on your graphics card."]),
            vec![("go-start", "Start with acceleration", Go::Start { safe: false }), ("go-back", "Back to the guest tools", Go::Step(Some(Setup::Tools)))]),
        (Setup::Accelerate, _) if vm.safe => (
            say(&["Everything is installed. Save your work in it: it is shut down, and started again with acceleration."]),
            vec![("go-fast", "Restart with acceleration", Go::Restart { safe: false }), ("go-back", "Back to the guest tools", Go::Step(Some(Setup::Tools)))]),
        // The backend sees the frames, but not whether they are the desktop.
        (Setup::Accelerate, _) if vm.guest.as_ref().is_some_and(|g| g.first_frame == Some(false)) => (
            say(&["Waiting for its first picture. This can take a minute.",
                  "If the window stays dark, the guest tools don't work: go back and install them again."]),
            vec![("go-back", "Back to the guest tools", Go::Back)]),
        (Setup::Accelerate, _) => (
            say(&["Its picture comes from your graphics card now. Does the desktop show in the window?"]),
            vec![("go-done", "Yes, it works", Go::Step(None)), ("go-back", "No, back to the guest tools", Go::Back)]),
        (Setup::Unknown, _) => (say(&["This step is newer than this manager."]), vec![]),
    }
}

impl Manager {
    fn go(&mut self, go: Go, vm: &Vm, window: &mut Window, cx: &mut Context<Self>) {
        let name = vm.name.clone();
        let start = |safe| Start { safe, ..Start::default() };
        let change = |setup, iso| Order::Change(name.clone(), Change { setup: Some(setup), iso, ..Change::default() });
        match go {
            Go::Start { safe } => self.order(Order::Start(name, start(safe)), cx),
            Go::Restart { safe } => self.restart(name, start(safe), cx),
            Go::Step(s) => self.order(change(s, None), cx),
            Go::Installed => self.order(change(Some(Setup::Tools), Some(None)), cx),
            Go::Back => {
                self.order(change(Some(Setup::Tools), None), cx);
                self.restart(name, start(true), cx);
            }
            Go::Settings => self.open_form(Some(vm.clone()), window, cx),
        }
    }

    pub(super) fn setup(&self, step: Setup, vm: &Vm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, buttons) = advice(step, vm);
        let ready = self.host.as_ref().is_none_or(|h| h.ready);
        let blocked = self.lost.is_some() || self.other(vm).is_some();
        let index = match step { Setup::Install => 0, Setup::Tools => 1, _ => 2 };
        let steps = ["System", "Guest tools", "Graphics card"]; // short: three fit in the smallest window
        let row = buttons.into_iter().enumerate().map(|(i, (id, label, go))| {
            let starts = matches!(go, Go::Start { .. });
            let fast = matches!(go, Go::Start { safe: false } | Go::Restart { safe: false });
            let vm = vm.clone();
            Button::new(id).label(label).map(|b| if i == 0 && id != "go-back" { b.primary() } else { b.outline() })
                .disabled(self.lost.is_some() || starts && blocked || fast && !ready)
                .on_click(cx.listener(move |m, _, window, cx| m.go(go.clone(), &vm, window, cx)))
        }).collect::<Vec<_>>();
        let vm = vm.clone();
        v_flex().id("setup").gap_4().p_4().rounded_lg().border_1().border_color(cx.theme().border)
            .child(Stepper::new("steps").selected_index(index).disabled(true)
                .items(steps.map(|s| StepperItem::new().child(Label::new(s).text_sm()))))
            .child(v_flex().gap_1().children(text.into_iter().map(|t| Label::new(t).text_sm())))
            .child(h_flex().gap_2().flex_wrap().children(row)
                .child(Button::new("go-skip").label("Set it up without help").ghost().disabled(self.lost.is_some())
                    .on_click(cx.listener(move |m, _, window, cx| m.go(Go::Step(None), &vm, window, cx)))))
    }
}
