//! The settings of a VM, to fill in: for a new one, or to change one there is.
use super::*;
use desklab_api::{Change, Create, Settings};
use gpui_kit::component::{
    form::{field, v_form},
    input::{Input, InputState, NumberInput},
};

pub struct Form {
    /// Whose settings; none for a new VM.
    vm: Option<Vm>,
    name: Entity<InputState>,
    cpus: Entity<InputState>,
    memory: Entity<InputState>,
    video: Entity<InputState>,
    disk: Entity<InputState>,
    iso: Entity<InputState>,
    pub(super) problem: Option<String>,
    /// The name it was sent with, until the service answers.
    sent: Option<String>,
}

/// What is in the fields.
#[derive(Clone, Debug, PartialEq)]
struct Filled {
    name: String,
    cpus: u32,
    memory_mib: u32,
    video_memory_mib: u32,
    disk_gib: u32,
    iso: Option<String>,
}

impl Filled {
    fn create(self) -> Create {
        Create { name: self.name, cpus: self.cpus, memory_mib: self.memory_mib, video_memory_mib: self.video_memory_mib,
                 disk_gib: self.disk_gib, iso: self.iso }
    }

    /// Only what is different from now.
    fn change(self, now: &Settings) -> Change {
        let new = |a: u32, b: u32| (a != b).then_some(a);
        Change { cpus: new(self.cpus, now.cpus), memory_mib: new(self.memory_mib, now.memory_mib),
                 video_memory_mib: new(self.video_memory_mib, now.video_memory_mib),
                 iso: (self.iso != now.iso).then_some(self.iso), ..Change::default() }
    }
}

/// MiB as GiB, without ".0".
fn in_gib(mib: u32) -> String { (mib as f64 / 1024.).to_string() }

/// GiB as MiB; halves and quarters are fine where the service takes them.
fn from_gib(text: &str, what: &str) -> Result<u32, String> {
    match text.trim().parse::<f64>() {
        Ok(g) if (0.0..1e6).contains(&g) => Ok((g * 1024.).round() as u32),
        _ => Err(format!("{what}: a number of GiB")),
    }
}

fn whole(text: &str, what: &str) -> Result<u32, String> {
    text.trim().parse().map_err(|_| format!("{what}: a whole number"))
}

impl Form {
    fn new(vm: Option<Vm>, host: Option<&Host>, window: &mut Window, cx: &mut Context<Manager>) -> Form {
        // A computer smaller than the usual VM gets one that leaves it something.
        let usual = Create::new("");
        let cpus = host.map_or(usual.cpus, |h| if h.cpus == 0 { usual.cpus } else { usual.cpus.min(h.cpus) });
        let memory = host.map_or(usual.memory_mib, |h| usual.memory_mib.min((h.memory_mib / 2048 * 1024) as u32).max(2048));
        let s = vm.as_ref().map_or(Settings { cpus, memory_mib: memory, video_memory_mib: usual.video_memory_mib, ssh_port: None, iso: None },
                                   |v| v.settings.clone());
        let mut text = |value: String, hint: &str| {
            let hint = hint.to_owned();
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let f = Form {
            name: text(String::new(), "fedora"),
            iso: text(s.iso.clone().unwrap_or_default(), "/home/…/installer.iso"),
            cpus: text(s.cpus.to_string(), ""),
            memory: text(in_gib(s.memory_mib), ""),
            video: text(in_gib(s.video_memory_mib), ""),
            disk: text(usual.disk_gib.to_string(), ""),
            vm, problem: None, sent: None,
        };
        for (field, least) in [(&f.cpus, 1.), (&f.memory, 2.), (&f.video, 1.), (&f.disk, 8.)] {
            field.update(cx, |s, cx| { s.set_step(gpui_kit::component::input::NumberStep::Fixed(1.), window, cx); s.set_min(Some(least), window, cx) });
        }
        if f.vm.is_none() { f.name.update(cx, |s, cx| s.focus(window, cx)); }
        f
    }

    fn filled(&self, cx: &App) -> Result<Filled, String> {
        let text = |f: &Entity<InputState>| f.read(cx).value().trim().to_owned();
        let iso = text(&self.iso);
        let f = Filled {
            name: self.vm.as_ref().map_or_else(|| text(&self.name), |v| v.name.clone()),
            cpus: whole(&text(&self.cpus), "Processors")?,
            memory_mib: from_gib(&text(&self.memory), "Memory")?,
            video_memory_mib: from_gib(&text(&self.video), "Video memory")?,
            disk_gib: whole(&text(&self.disk), "Disk")?,
            iso: (!iso.is_empty()).then_some(iso),
        };
        if f.name.is_empty() { return Err("Give it a name.".into()); }
        if self.vm.is_none() && f.iso.is_none() { return Err("Choose the installer of the system, an ISO file.".into()); }
        Ok(f)
    }
}

impl Manager {
    pub(super) fn open_form(&mut self, vm: Option<Vm>, window: &mut Window, cx: &mut Context<Self>) {
        // A second press on "New" doesn't throw away what is typed already.
        if vm.is_none() && self.form.as_ref().is_some_and(|f| f.vm.is_none()) { return; }
        self.form = Some(Form::new(vm, self.host.as_ref(), window, cx));
        cx.notify();
    }

    /// The service's answer, if the form waits for one for this VM. Tells whether it did.
    pub(super) fn form_answer(&mut self, name: &str, problem: Option<&Problem>) -> bool {
        let Some(f) = self.form.as_mut().filter(|f| f.sent.as_deref() == Some(name)) else { return false };
        match problem {
            Some(p) => (f.problem, f.sent) = (Some(p.message.clone()), None),
            None => self.form = None,
        }
        true
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut().filter(|f| f.sent.is_none()) else { return };
        cx.notify();
        let filled = match f.filled(cx) {
            Ok(x) => x,
            Err(e) => { f.problem = Some(e); return }
        };
        let name = filled.name.clone();
        let order = match &f.vm {
            None => Order::Create(filled.create()),
            Some(vm) => {
                let change = filled.change(&vm.settings);
                if change == Change::default() { self.form = None; return; }
                Order::Change(name.clone(), change)
            }
        };
        (f.sent, f.problem) = (Some(name), None);
        self.order(order, cx);
    }

    /// The desktop's own file chooser.
    fn choose_iso(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false,
                                                             prompt: Some("Choose the installer".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update_in(cx, |m, window, cx| {
                let Some(f) = m.form.as_mut() else { return };
                match answer {
                    Ok(Some(paths)) => if let Some(p) = paths.first() {
                        let p = p.display().to_string();
                        f.iso.update(cx, |s, cx| s.set_value(p, window, cx));
                    },
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!("desklab-manager: file chooser: {e}");
                        f.problem = Some("The file chooser did not open. Type the file's path instead.".into());
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn form(&self, f: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (cpus, memory, free) = self.host.as_ref().map_or((0, 0, 0), |h| (h.cpus, h.memory_mib / 1024, h.disk_free_gib));
        let has = |n: u64, what: &str| if n == 0 { String::new() } else { format!("This computer has {n}{what}.") };
        let number = |state: &Entity<InputState>, label: &'static str| NumberInput::new(state).accessibility_label(label).w(px(160.));
        let new = f.vm.is_none();
        let iso = h_flex().gap_2().w_full()
            .child(div().flex_1().child(Input::new(&f.iso).aria_label("Installer").cleanable(true)))
            .child(Button::new("choose").label("Choose…").outline().on_click(cx.listener(|m, _, window, cx| m.choose_iso(window, cx))));
        let form = v_form().columns(2)
            .when(new, |d| d.child(field().col_span(2).label("Name").description("Up to 32 characters: a-z, 0-9 and -. It can't be changed later.")
                .child(Input::new(&f.name).aria_label("Name"))))
            .child(field().col_span(2).label("Installer").child(iso).description(if new {
                "An ISO file, as downloaded. Fedora, Ubuntu and Pop!_OS can use the GPU after the setup."
            } else { "The ISO file in the virtual CD drive. Empty takes it out." }))
            .child(field().label("Processors").child(number(&f.cpus, "Processors")).description(has(cpus.into(), "")))
            .child(field().label("Memory, GiB").child(number(&f.memory, "Memory")).description(has(memory, " GiB")))
            .child(field().label("Video memory, GiB").child(number(&f.video, "Video memory"))
                .description("At most. The rest of the card's stays for your desktop."))
            .when(new, |d| d.child(field().label("Disk, GiB").child(number(&f.disk, "Disk"))
                .description(format!("It grows as it fills; {free} GiB are free. It can't be changed later."))));
        let (title, send) = match &f.vm {
            None => ("New virtual machine".to_owned(), "Create"),
            Some(v) => (format!("Settings of {}", v.name), "Save"),
        };
        let running = f.vm.as_ref().is_some_and(|v| self.vms.iter().any(|n| n.name == v.name && n.state != State::Off));
        let fields = v_flex().id("form").flex_1().min_h_0().overflow_y_scroll().p_6().gap_5()
            .child(Label::new(title).text_xl())
            .when(running, |d| d.child(Alert::info("later", "It is running. Changes apply when it is started again.")))
            .child(form);
        // The buttons and what is wrong stay in sight, however small the window is.
        let foot = v_flex().px_6().py_4().gap_3().border_t_1().border_color(cx.theme().border)
            .when_some(f.problem.clone(), |d, p| d.child(Alert::error("form-problem", p)))
            .child(h_flex().gap_2()
                .child(Button::new("send").label(send).primary().loading(f.sent.is_some())
                    .disabled(f.sent.is_some() || self.lost.is_some()).on_click(cx.listener(|m, _, _, cx| m.submit(cx))))
                .child(Button::new("cancel").label("Cancel").outline()
                    .on_click(cx.listener(|m, _, _, cx| { m.form = None; cx.notify() }))));
        v_flex().flex_1().min_w_0().h_full().child(fields).child(foot)
    }
}
