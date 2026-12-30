//! Real clicks in a window without a screen: what is shown, and what is asked of the service.
use super::*;
use core::prelude::v1::test; // not GPUI's, which its own macro would find again
use async_channel::unbounded;
use desklab_api::{Change, Code, Create, Driver, Settings, Setup};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{TestAppContext, WindowHandle, base::Root};

/// As in main.rs.
const WINDOW: (f32, f32) = (860., 620.); // less the shadow

struct Bench { view: Entity<Manager>, window: WindowHandle<Root>, orders: Receiver<Order>, updates: Sender<Update> }

fn vm(name: &str, state: State) -> Vm {
    Vm { name: name.into(), state, safe: false, temporary: false, since: None, progress: None,
         settings: Settings { cpus: 8, memory_mib: 8192, video_memory_mib: 6144, ssh_port: None, iso: None },
         disk: None, guest: None, window: state == State::Running, removable: false, setup: None, problem: None }
}

fn host(level: Level) -> Host {
    Host { ready: level != Level::Stop, max_running: 1, kvm: true, libraries: true, cpus: 16, memory_mib: 32000, disk_free_gib: 100,
           driver: Driver { version: Some("1.2.3".into()), level, message: "the driver".into(), reason: None } }
}

impl Bench {
    fn new(cx: &mut TestAppContext, level: Level, vms: Vec<Vm>) -> Bench {
        cx.update(gpui_kit::init);
        let ((send, orders), (updates, receive)) = (unbounded(), unbounded());
        let view = cx.new(|cx| Manager::new(send, receive, cx));
        let shown = view.clone();
        let window = cx.open_window(size(px(WINDOW.0), px(WINDOW.1)), |window, cx| Root::new(shown, window, cx));
        let b = Bench { view, window, orders, updates };
        b.tell(cx, Event::Snapshot { host: host(level), vms });
        b
    }
    fn update(&self, cx: &mut TestAppContext, u: Update) {
        self.updates.try_send(u).unwrap();
        cx.run_until_parked();
    }
    fn tell(&self, cx: &mut TestAppContext, e: Event) { self.update(cx, Update::Event(e)) }
    fn with<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let r = cx.update_window(self.window.into(), |_, window, cx| { window.render_frame(cx); f(window, cx) }).unwrap();
        cx.run_until_parked();
        r
    }
    /// Clicks the one thing with this name, as a person finds it.
    fn click(&self, cx: &mut TestAppContext, label: &str) {
        self.with(cx, |window, cx| {
            let e = window.find_by_label(label);
            assert!(e.visible() && e.bounds().bottom() <= px(WINDOW.1), "{label} is out of sight");
            let at = e.bounds().center();
            use gpui_kit::test::TestEventExt;
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
    }
    fn shows(&self, cx: &mut TestAppContext, label: &str) -> bool {
        self.with(cx, |window, _| window.find_all_by_label(label).iter().any(|e| e.visible()))
    }
    /// Whether this text can be read somewhere.
    fn says(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.with(cx, |window, _| gpui_kit::base::test_support::texts(window).iter().any(|t| t.visible() && t.text().contains(text)))
    }
    /// What the form says is wrong.
    fn wrong(&self, cx: &mut TestAppContext) -> String {
        self.view.read_with(cx, |m, _| m.form.as_ref().and_then(|f| f.problem.clone()).unwrap_or_default())
    }
    fn order(&self) -> Option<Order> { self.orders.try_recv().ok() }
}

#[test]
fn times_are_local() {
    let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(1));
    assert_eq!(day_in("2026-12-23T23:13:00Z", zone.clone()), "2026-12-24 00:13");
    assert_eq!(day_in("soon", zone), "soon");
}

#[gpui_kit::test]
async fn starts_and_stops(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![vm("a", State::Off), vm("b", State::Off)]);
    b.click(cx, "Start");
    assert_eq!(b.order(), Some(Order::Start("a".into(), Start::default())));
    b.tell(cx, Event::Vm(Box::new(vm("a", State::Starting))));
    assert!(!b.shows(cx, "Start") && b.shows(cx, "Cut power…"));
    b.tell(cx, Event::Vm(Box::new(vm("a", State::Running))));
    assert!(!b.shows(cx, "Open window"));
    b.click(cx, "Shut down");
    assert_eq!(b.order(), Some(Order::Stop("a".into(), Stop::default())));
}

#[gpui_kit::test]
async fn a_download_can_be_cancelled(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![Vm { progress: Some("downloading 10%".into()), ..vm("a", State::Starting) }]);
    assert!(b.says(cx, "downloading 10%") && !b.shows(cx, "Cut power…"));
    b.click(cx, "Cancel");
    assert_eq!(b.order(), Some(Order::Stop("a".into(), Stop::default())));
    b.tell(cx, Event::Vm(Box::new(vm("a", State::Starting))));
    assert!(!b.says(cx, "downloading 10%") && b.shows(cx, "Cut power…"));
    let g = desklab_api::Guest { module: true, first_frame: Some(true), libraries: Some("595.112.07".into()), ..Default::default() };
    // The list of facts isn't among the texts that `says` finds.
    assert_eq!(tools_text(&Vm { guest: Some(g), ..vm("a", State::Running) }).as_deref(), Some("working, NVIDIA 595.112.07"));
}

#[gpui_kit::test]
async fn a_closed_window_opens_again(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![Vm { window: false, ..vm("a", State::Running) }]);
    b.click(cx, "Open window");
    assert_eq!(b.order(), Some(Order::Window("a".into())));
}

#[gpui_kit::test]
async fn only_one_runs(cx: &mut TestAppContext) {
    // The one that runs is shown first.
    let b = Bench::new(cx, Level::Ok, vec![vm("a", State::Off), vm("b", State::Running)]);
    assert!(b.shows(cx, "Shut down"));
    b.click(cx, "a, Off");
    b.click(cx, "Start");
    assert_eq!(b.order(), None);
    // It ends, and the way is free.
    b.tell(cx, Event::Vm(Box::new(vm("b", State::Off))));
    b.click(cx, "Start");
    assert_eq!(b.order(), Some(Order::Start("a".into(), Start::default())));
}

#[gpui_kit::test]
async fn cutting_the_power_asks_first(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![vm("a", State::Stopping)]);
    b.click(cx, "Cut power…");
    assert_eq!(b.order(), None);
    b.click(cx, "Cancel");
    assert_eq!(b.order(), None);
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    b.click(cx, "Cut power…");
    b.click(cx, "Cut power");
    assert_eq!(b.order(), Some(Order::Stop("a".into(), Stop { force: true })));
}

#[gpui_kit::test]
async fn an_unsupported_driver_leaves_safe_mode(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Stop, vec![vm("a", State::Off)]);
    b.click(cx, "Start");
    assert_eq!(b.order(), None);
    b.click(cx, "Start in safe mode");
    assert_eq!(b.order(), Some(Order::Start("a".into(), Start { safe: true, ..Start::default() })));
}

#[gpui_kit::test]
async fn problems_offer_a_way_out(cx: &mut TestAppContext) {
    let p = Problem::new(Code::StopTimeout, "a did not shut down").offer(&[Action::Stop, Action::StopForce, Action::Unknown]);
    let b = Bench::new(cx, Level::Ok, vec![Vm { problem: Some(p), ..vm("a", State::Running) }]);
    assert!(b.shows(cx, "Cut power…"));
    // Once it is off, there is nothing to stop.
    let p = Problem::new(Code::Crashed, "a stopped").offer(&[Action::Start, Action::Stop]);
    b.tell(cx, Event::Vm(Box::new(Vm { problem: Some(p), ..vm("a", State::Off) })));
    assert!(!b.shows(cx, "Shut down"));
    b.click(cx, "Start again");
    assert_eq!(b.order(), Some(Order::Start("a".into(), Start::default())));
    // A refused order is a problem too, until the next order.
    b.tell(cx, Event::Vm(Box::new(vm("a", State::Off))));
    b.update(cx, Update::Refused("a".into(), Problem::new(Code::StartFailed, "no").offer(&[Action::StartSafe])));
    assert!(b.shows(cx, "Start in safe mode"));
    b.click(cx, "Start");
    assert!(!b.shows(cx, "Start in safe mode"));
}

#[gpui_kit::test]
async fn the_list_follows(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![vm("b", State::Off)]);
    b.tell(cx, Event::Vm(Box::new(vm("a", State::Off))));
    assert!(b.shows(cx, "a, Off") && b.shows(cx, "b, Off"));
    b.tell(cx, Event::VmDeleted { name: "b".into() });
    assert!(!b.shows(cx, "b, Off"));
    b.click(cx, "Start"); // the other one is chosen now
    assert_eq!(b.order(), Some(Order::Start("a".into(), Start::default())));
    b.update(cx, Update::Lost(Problem::new(Code::Internal, "gone")));
    b.click(cx, "Start");
    assert_eq!(b.order(), None);
}

// --- the assistant, the settings and the disk

fn new_vm(step: Setup, state: State, safe: bool) -> Vm {
    let off = vm("new", state);
    Vm { removable: true, setup: Some(step), safe, settings: Settings { iso: Some("/x/the installer.iso".into()), ..off.settings.clone() }, ..off }
}

impl Bench {
    fn tell_vm(&self, cx: &mut TestAppContext, v: Vm) { self.tell(cx, Event::Vm(Box::new(v))) }
    /// Puts this into a field, in place of what is there.
    fn fill(&self, cx: &mut TestAppContext, label: &str, text: &str) {
        self.click(cx, label);
        self.with(cx, |window, cx| { window.press("ctrl-a", cx); window.press("backspace", cx); window.input(text, cx) });
    }
    /// The dialogs come and go with an animation.
    fn settle(&self, cx: &mut TestAppContext) { cx.executor().advance_clock(std::time::Duration::from_secs(1)); cx.run_until_parked(); }
    fn change(&self) -> (String, Change) {
        match self.order() { Some(Order::Change(n, c)) => (n, c), o => panic!("{o:?}") }
    }
}

#[gpui_kit::test]
async fn a_new_one(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![]);
    b.click(cx, "New virtual machine");
    b.click(cx, "Create");
    assert_eq!(b.order(), None); // no name
    assert!(b.wrong(cx) == "Give it a name.");
    b.fill(cx, "Name", "new");
    b.click(cx, "New virtual machine"); // changes nothing
    b.click(cx, "Create");
    assert!(b.order().is_none() && b.wrong(cx) == "Choose the installer of the system, an ISO file.");
    // The desktop's file chooser, once cancelled.
    b.click(cx, "Choose…");
    cx.simulate_path_prompt_response(|_| None);
    b.click(cx, "Choose…");
    cx.simulate_path_prompt_response(|o| { assert!(o.files && !o.multiple); Some(vec!["/x/the installer.iso".into()]) });
    cx.run_until_parked();
    b.fill(cx, "Processors", "4");
    b.fill(cx, "Memory", "6");
    b.fill(cx, "Disk", "40");
    b.click(cx, "Create");
    let want = Create { cpus: 4, memory_mib: 6144, disk_gib: 40, iso: Some("/x/the installer.iso".into()), ..Create::new("new") };
    assert_eq!(b.order(), Some(Order::Create(want)));
    b.click(cx, "Create"); // pressed twice
    assert_eq!(b.order(), None);
    // Refused: the form stays, with what is in it.
    b.update(cx, Update::Refused("new".into(), Problem::new(Code::NameTaken, "there is one already")));
    assert!(b.wrong(cx) == "there is one already");
    b.click(cx, "Create");
    assert!(matches!(b.order(), Some(Order::Create(_))));
    b.update(cx, Update::Saved(Box::new(new_vm(Setup::Install, State::Off, false))));
    assert!(b.shows(cx, "new, Off") && b.shows(cx, "Start the installer") && !b.shows(cx, "Create"));
}

#[gpui_kit::test]
async fn numbers_are_checked(cx: &mut TestAppContext) {
    let b = Bench::new(cx, Level::Ok, vec![vm("a", State::Off)]);
    b.click(cx, "Settings");
    b.fill(cx, "Memory", "");
    b.click(cx, "Save");
    assert!(b.order().is_none() && b.wrong(cx) == "Memory: a number of GiB");
    b.click(cx, "Cancel");
    assert!(b.shows(cx, "Start"));
}

#[gpui_kit::test]
async fn settings_change(cx: &mut TestAppContext) {
    let with_iso = Vm { settings: Settings { iso: Some("/x/a.iso".into()), ..vm("a", State::Off).settings }, ..vm("a", State::Running) };
    let b = Bench::new(cx, Level::Ok, vec![with_iso]);
    b.click(cx, "Settings");
    b.click(cx, "Save"); // nothing changed
    assert!(b.order().is_none() && b.shows(cx, "Shut down"));
    b.click(cx, "Settings");
    b.fill(cx, "Video memory", "4");
    b.fill(cx, "Installer", " ");
    b.click(cx, "Save");
    assert_eq!(b.change(), ("a".into(), Change { video_memory_mib: Some(4096), iso: Some(None), ..Change::default() }));
    b.update(cx, Update::Saved(Box::new(vm("a", State::Running))));
    assert!(b.shows(cx, "Shut down"));
}

#[gpui_kit::test]
async fn the_assistant_leads_to_the_end(cx: &mut TestAppContext) {
    let start = |safe| Some(Order::Start("new".into(), Start { safe, ..Start::default() }));
    let stop = || Some(Order::Stop("new".into(), Stop::default()));
    let setup = |s, iso| ("new".to_owned(), Change { setup: Some(s), iso, ..Change::default() });
    let b = Bench::new(cx, Level::Ok, vec![new_vm(Setup::Install, State::Off, false)]);
    assert!(!b.shows(cx, "Start")); // one way to go on
    b.click(cx, "Start the installer");
    assert_eq!(b.order(), start(true));
    b.tell_vm(cx, new_vm(Setup::Install, State::Running, true));
    b.click(cx, "The system is installed");
    assert_eq!(b.change(), setup(Some(Setup::Tools), Some(None)));
    b.tell_vm(cx, new_vm(Setup::Tools, State::Running, true));
    b.click(cx, "The guest tools are installed");
    assert_eq!(b.change(), setup(Some(Setup::Accelerate), None));
    b.tell_vm(cx, new_vm(Setup::Accelerate, State::Running, true));
    b.click(cx, "Restart with acceleration");
    assert_eq!((b.order(), b.order()), (stop(), None));
    b.tell_vm(cx, new_vm(Setup::Accelerate, State::Stopping, true));
    assert_eq!(b.order(), None);
    b.tell_vm(cx, new_vm(Setup::Accelerate, State::Off, false));
    assert_eq!((b.order(), b.order()), (start(false), None));
    let on = |frame| Vm { guest: Some(desklab_api::Guest { module: frame, first_frame: Some(frame), ..Default::default() }), ..new_vm(Setup::Accelerate, State::Running, false) };
    b.tell_vm(cx, on(false));
    assert!(!b.shows(cx, "Yes, it works"));
    b.tell_vm(cx, on(true));
    b.click(cx, "Yes, it works");
    assert_eq!(b.change(), setup(None, None));
    b.tell_vm(cx, Vm { setup: None, ..on(true) });
    assert!(!b.shows(cx, "Set it up without help"));
}

#[gpui_kit::test]
async fn no_picture_goes_back_to_the_tools(cx: &mut TestAppContext) {
    let dark = Vm { guest: Some(desklab_api::Guest { first_frame: Some(false), ..Default::default() }), ..new_vm(Setup::Accelerate, State::Running, false) };
    let b = Bench::new(cx, Level::Ok, vec![dark]);
    b.click(cx, "Back to the guest tools");
    assert_eq!(b.change().1.setup, Some(Some(Setup::Tools)));
    assert_eq!(b.order(), Some(Order::Stop("new".into(), Stop::default())));
    // It doesn't shut down. When that is over, nothing starts by surprise.
    b.tell_vm(cx, Vm { problem: Some(Problem::new(Code::StopTimeout, "still on")), ..new_vm(Setup::Tools, State::Running, false) });
    b.tell_vm(cx, new_vm(Setup::Tools, State::Off, false));
    assert_eq!(b.order(), None);
    b.click(cx, "Start in safe mode");
    assert_eq!(b.order(), Some(Order::Start("new".into(), Start { safe: true, ..Start::default() })));
}

#[gpui_kit::test]
async fn the_disk_is_saved_and_put_back(cx: &mut TestAppContext) {
    let with = |checkpoint: Option<&str>| Vm { removable: true, disk: Some(desklab_api::Disk { size_gib: 64., used_gib: 9., checkpoint: checkpoint.map(Into::into) }), ..vm("a", State::Off) };
    let b = Bench::new(cx, Level::Ok, vec![with(None)]);
    b.click(cx, "More");
    b.click(cx, "Go back to the saved state…"); // there is none
    assert_eq!(b.order(), None);
    b.click(cx, "Save this state");
    assert_eq!(b.order(), Some(Order::Save("a".into())));
    b.tell_vm(cx, with(Some("2026-12-23T20:13:00Z")));
    for (item, yes, order) in [("Save this state", "Replace", Order::Save("a".into())),
                               ("Go back to the saved state…", "Go back", Order::GoBack("a".into())),
                               ("Delete…", "Delete", Order::Delete("a".into()))] {
        for (button, want) in [("Cancel", None), (yes, Some(order))] {
            b.settle(cx);
            b.click(cx, "More");
            b.click(cx, item);
            assert_eq!(b.order(), None, "{item} must ask first");
            b.click(cx, button);
            assert_eq!(b.order(), want);
        }
    }
    b.tell(cx, Event::VmDeleted { name: "a".into() });
    assert!(b.says(cx, "No virtual machines yet"));
}
