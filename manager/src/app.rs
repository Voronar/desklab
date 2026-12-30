//! The window: the VMs on the left, the chosen one on the right, this computer at the bottom.
use crate::link::{Order, Update};
use async_channel::{Receiver, Sender};
use desklab_api::{Action, Event, Host, Level, Problem, Start, State, Stop, Vm};
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable, TitleBar, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants, DropdownButton},
    description_list::DescriptionList,
    h_flex,
    label::Label,
    menu::{DropdownMenu, PopupMenuItem},
    sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem},
    status_bar::StatusBar,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::BTreeMap;

mod form;
mod setup;

pub struct Manager {
    orders: Sender<Order>,
    host: Option<Host>,
    vms: Vec<Vm>,
    chosen: Option<String>,
    /// What the service answered to an order it refused, until the next one for that VM.
    refused: BTreeMap<String, Problem>,
    lost: Option<Problem>,
    /// Filled in now, in place of the chosen VM.
    form: Option<form::Form>,
    /// VMs that are shut down to be started again, and how.
    restarts: BTreeMap<String, Start>,
}

pub fn state_text(vm: &Vm) -> &'static str {
    match vm.state {
        State::Off => "Off",
        State::Starting => "Starting",
        State::Running if vm.safe => "Running in safe mode",
        State::Running => "Running",
        State::Stopping => "Shutting down",
        State::Saving => "Saving",
    }
}

/// Whether the guest can use the GPU, as far as anyone can tell from outside.
fn tools_text(vm: &Vm) -> Option<String> {
    use desklab_api::Setup;
    let text = match &vm.guest {
        Some(g) => {
            let what = match g {
                g if g.first_frame == Some(true) => "working",
                g if g.module => "connected, no picture yet",
                _ => "not connected",
            };
            match &g.libraries { Some(v) => format!("{what}, NVIDIA {v}"), None => what.into() }
        }
        None if matches!(vm.setup, Some(Setup::Install | Setup::Tools)) => "not installed yet".into(),
        None => return None,
    };
    Some(text)
}

fn gib(mib: u32) -> String {
    if mib % 1024 == 0 { format!("{} GiB", mib / 1024) } else { format!("{:.1} GiB", mib as f32 / 1024.) }
}

/// "2026-12-23T20:13:00Z" as "2026-12-23 21:13", the time here
fn day(time: &str) -> String { day_in(time, jiff::tz::TimeZone::system()) }

fn day_in(time: &str, zone: jiff::tz::TimeZone) -> String {
    match time.parse::<jiff::Timestamp>() {
        Ok(t) => t.to_zoned_datetime(zone).strftime("%Y-%m-%d %H:%M").to_string(),
        Err(_) => time.to_owned(),
    }
}

impl Manager {
    pub fn new(orders: Sender<Order>, updates: Receiver<Update>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            while let Ok(u) = updates.recv().await {
                if this.update(cx, |m, cx| { m.take(u); cx.notify() }).is_err() { break }
            }
        }).detach();
        Manager { orders, host: None, vms: vec![], chosen: None, refused: BTreeMap::new(), lost: None,
                  form: None, restarts: BTreeMap::new() }
    }

    fn take(&mut self, update: Update) {
        match update {
            Update::Lost(p) => self.lost = Some(p),
            Update::Refused(name, p) => {
                self.restarts.remove(&name);
                if !self.form_answer(&name, Some(&p)) { self.refused.insert(name, p); }
            }
            // The event about it may come later, and only a VM in the list can be chosen.
            Update::Saved(vm) => {
                if self.form_answer(&vm.name, None) { self.chosen = Some(vm.name.clone()); }
                self.put(*vm);
            }
            Update::Event(e) => {
                self.lost = None;
                match e {
                    Event::Snapshot { host, vms } => (self.host, self.vms) = (Some(host), vms),
                    Event::Host(host) => self.host = Some(host),
                    Event::VmDeleted { name } => self.vms.retain(|v| v.name != name),
                    Event::Vm(vm) => self.put(*vm),
                }
            }
        }
        if !self.vms.iter().any(|v| Some(&v.name) == self.chosen.as_ref()) {
            // The one that runs is most likely what this window was opened for.
            let first = self.vms.iter().find(|v| v.state != State::Off).or(self.vms.first());
            self.chosen = first.map(|v| v.name.clone());
        }
        self.start_again();
    }

    fn put(&mut self, vm: Vm) {
        match self.vms.iter_mut().find(|v| v.name == vm.name) {
            Some(v) => *v = vm,
            None => {
                self.vms.push(vm);
                self.vms.sort_by(|a, b| a.name.cmp(&b.name));
            }
        }
    }

    /// Shuts a VM down, and starts it once it is off. Closing this window in between leaves it off.
    fn restart(&mut self, name: String, how: Start, cx: &mut Context<Self>) {
        if let Some(v) = self.vms.iter_mut().find(|v| v.name == name) { v.problem = None; } // an old one
        self.order(Order::Stop(name.clone(), Stop::default()), cx);
        self.restarts.insert(name, how);
    }

    fn start_again(&mut self) {
        let vms = &self.vms;
        let orders = &self.orders;
        self.restarts.retain(|name, how| match vms.iter().find(|v| v.name == *name) {
            Some(v) if v.state != State::Off && v.problem.is_some() => false, // it didn't shut down; that is shown
            Some(v) if v.state == State::Off => { let _ = orders.send_blocking(Order::Start(name.clone(), how.clone())); false }
            Some(_) => true,
            None => false,
        });
    }

    fn order(&mut self, order: Order, cx: &mut Context<Self>) {
        self.refused.remove(order.name());
        if matches!(order, Order::Start(..) | Order::Stop(..)) { self.restarts.remove(order.name()); }
        let _ = self.orders.send_blocking(order); // it has no limit, so this doesn't wait
        cx.notify();
    }

    fn act(&mut self, action: Action, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.to_owned();
        match action {
            Action::Start => self.order(Order::Start(name, Start::default()), cx),
            Action::StartSafe => self.order(Order::Start(name, Start { safe: true, ..Start::default() }), cx),
            Action::Stop => self.order(Order::Stop(name, Stop::default()), cx),
            Action::StopForce => Self::confirm_cut(name, window, cx),
            Action::Unknown => {}
        }
    }

    fn confirm_cut(name: String, window: &mut Window, cx: &mut Context<Self>) {
        Self::confirm(format!("Cut the power of {name}?"), "Work that isn't saved in it is lost.".into(), "Cut power",
                      Order::Stop(name, Stop { force: true }), window, cx);
    }

    /// Asks before an order that can't be undone.
    fn confirm(title: String, text: String, yes: &'static str, order: Order, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (me, order) = (me.clone(), order.clone());
            dialog.confirm().title(title.clone()).description(text.clone())
                .ok_text(yes).ok_variant(ButtonVariant::Danger).cancel_text("Cancel")
                .on_ok(move |_, _, cx| { me.update(cx, |m, cx| m.order(order.clone(), cx)); true })
        });
    }

    fn save_state(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.vms.iter().find(|v| v.name == name).and_then(|v| v.disk.as_ref()?.checkpoint.clone());
        let order = Order::Save(name.into());
        match old {
            None => self.order(order, cx),
            Some(t) => Self::confirm(format!("Replace the saved state of {name}?"),
                                     format!("There is one saved state per machine. The one from {} is gone after this.", day(&t)),
                                     "Replace", order, window, cx),
        }
    }

    fn go_back(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.vms.iter().find(|v| v.name == name).and_then(|v| v.disk.as_ref()?.checkpoint.clone()) else { return };
        Self::confirm(format!("Take {name} back to its saved state?"), format!("Everything changed in it since {} is lost.", day(&t)),
                      "Go back", Order::GoBack(name.into()), window, cx);
    }

    fn delete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        Self::confirm(format!("Delete {name}?"), "Its disk is deleted with everything on it, the saved state too.".into(),
                      "Delete", Order::Delete(name.into()), window, cx);
    }

    /// Settings, and what can be done with the disk while it is off.
    fn more(&self, vm: &Vm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (me, v) = (cx.entity(), vm.clone());
        let can_go_back = vm.disk.as_ref().is_some_and(|d| d.checkpoint.is_some());
        let (off, name, removable) = (vm.state == State::Off, vm.name.clone(), vm.removable);
        h_flex().gap_2()
            .child(Button::new("settings").label("Settings").outline().disabled(self.lost.is_some())
                .on_click(cx.listener(move |m, _, window, cx| m.open_form(Some(v.clone()), window, cx))))
            .when(off, |r| r.child(Button::new("more").label("More").outline().dropdown_caret(true).disabled(self.lost.is_some())
                .dropdown_menu(move |menu, _, _| {
                    let entry = |label, run: fn(&mut Self, &str, &mut Window, &mut Context<Self>)| Self::entry(label, &name, &me, run);
                    menu.item(entry("Save this state", Self::save_state))
                        .item(entry("Go back to the saved state…", Self::go_back).disabled(!can_go_back))
                        .separator()
                        .item(entry("Delete…", Self::delete).danger().disabled(!removable))
                })))
    }

    // --- parts of the window

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.vms.iter().map(|vm| {
            let (name, on) = (vm.name.clone(), vm.state != State::Off);
            let failed = vm.problem.is_some() || self.refused.contains_key(&vm.name);
            SidebarMenuItem::new(vm.name.clone())
                .id(SharedString::from(format!("vm-{name}")))
                .accessibility_label(format!("{name}, {}", state_text(vm)))
                .active(self.chosen.as_ref() == Some(&vm.name))
                .suffix(move |_, cx| {
                    let color = if failed { cx.theme().danger } else { cx.theme().success };
                    div().size_2().rounded_full().when(on || failed, |d| d.bg(color))
                })
                .on_click(cx.listener(move |m, _, _, cx| { (m.chosen, m.form) = (Some(name.clone()), None); cx.notify() }))
        });
        let new = Button::new("new").label("New virtual machine").outline().w_full().disabled(self.lost.is_some() || self.host.is_none())
            .on_click(cx.listener(|m, _, window, cx| m.open_form(None, window, cx)));
        Sidebar::new("vms").collapsible(SidebarCollapsible::None).w(px(220.)).child(SidebarMenu::new().children(items)).footer(new)
    }

    /// One menu entry that acts on this VM.
    fn entry(label: &'static str, name: &str, me: &Entity<Self>, run: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static) -> PopupMenuItem {
        let (me, name) = (me.clone(), name.to_owned());
        PopupMenuItem::new(label).on_click(move |_, window, cx| me.update(cx, |m, cx| run(m, &name, window, cx)))
    }

    fn buttons(&self, vm: &Vm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (me, name) = (cx.entity(), vm.name.clone());
        let press = |action: Action| {
            let name = name.clone();
            cx.listener(move |m: &mut Self, _: &ClickEvent, window, cx| m.act(action, &name, window, cx))
        };
        let ready = self.host.as_ref().is_none_or(|h| h.ready);
        let cut = {
            let (me, name) = (me.clone(), name.clone());
            move |menu: component::menu::PopupMenu| {
                menu.item(Self::entry("Cut power…", &name, &me, |m, n, w, cx| m.act(Action::StopForce, n, w, cx)).danger())
            }
        };
        let row = h_flex().gap_2();
        match vm.state {
            State::Off => {
                let blocked = self.other(vm).is_some() || self.lost.is_some();
                row.child(DropdownButton::new("start-more")
                    .button(Button::new("start").label("Start").primary().disabled(blocked || !ready).on_click(press(Action::Start)))
                    .menu_accessibility_label("More ways to start")
                    .disabled(blocked)
                    .dropdown_menu(move |menu, _, _| {
                        menu.item(Self::entry("Start in safe mode", &name, &me, |m, n, w, cx| m.act(Action::StartSafe, n, w, cx)))
                            .item(Self::entry("Start a temporary copy", &name, &me, |m, n, _, cx| {
                                m.order(Order::Start(n.into(), Start { temporary: true, ..Start::default() }), cx)
                            }).disabled(!ready))
                    }))
            }
            State::Saving => row.child(Button::new("busy").label("Saving").loading(true).disabled(true)),
            // A download, before there is anything to cut the power of.
            State::Starting if vm.progress.is_some() => {
                row.child(Button::new("busy").label("Starting").loading(true).disabled(true))
                    .child(Button::new("cancel").label("Cancel").outline().on_click(press(Action::Stop)))
            }
            State::Starting | State::Stopping => {
                let label = if vm.state == State::Starting { "Starting" } else { "Shutting down" };
                row.child(Button::new("busy").label(label).loading(true).disabled(true))
                    .child(Button::new("cut").label("Cut power…").outline().on_click(press(Action::StopForce)))
            }
            State::Running => {
                let open = {
                    let name = name.clone();
                    cx.listener(move |m: &mut Self, _: &ClickEvent, _, cx| m.order(Order::Window(name.clone()), cx))
                };
                row.when(!vm.window, |r| r.child(Button::new("window").label("Open window").primary().on_click(open)))
                    .child(DropdownButton::new("stop-more").outline()
                        .button(Button::new("stop").label("Shut down").outline().on_click(press(Action::Stop)))
                        .menu_accessibility_label("More ways to stop")
                        .dropdown_menu(move |menu, _, _| cut(menu)))
            }
        }
    }

    /// Another VM that keeps this one from starting.
    fn other(&self, vm: &Vm) -> Option<&Vm> {
        let on: Vec<_> = self.vms.iter().filter(|v| !matches!(v.state, State::Off | State::Saving)).collect();
        let max = self.host.as_ref().map_or(1, |h| h.max_running as usize);
        if vm.state == State::Off && on.len() >= max { on.first().copied() } else { None }
    }

    fn problem(&self, p: &Problem, vm: &Vm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let buttons: Vec<_> = p.actions.iter().filter_map(|a| {
            let (id, label) = match a {
                Action::Start => ("fix-start", "Start again"),
                Action::StartSafe => ("fix-start-safe", "Start in safe mode"),
                Action::Stop => ("fix-stop", "Shut down"),
                Action::StopForce => ("fix-cut", "Cut power…"),
                Action::Unknown => return None,
            };
            let (a, name) = (*a, vm.name.clone());
            let useless = vm.state == State::Off && matches!(a, Action::Stop | Action::StopForce)
                || vm.state != State::Off && matches!(a, Action::Start | Action::StartSafe);
            (!useless).then(|| Button::new(id).label(label).small().outline()
                .on_click(cx.listener(move |m, _, window, cx| m.act(a, &name, window, cx))))
        }).collect();
        v_flex().id("problem").gap_2().child(Alert::error("problem-text", p.message.clone()))
            .when(!buttons.is_empty(), |d| d.child(h_flex().gap_2().children(buttons)))
    }

    fn details(&self, vm: &Vm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tag = match vm.state {
            State::Off => Tag::secondary(),
            State::Running => Tag::success().text_color(Hsla::black()),
            _ => Tag::info().text_color(Hsla::black()),
        };
        // This computer's driver first: with it, every start fails for the same reason.
        let host = self.host.as_ref().filter(|h| h.driver.level == Level::Stop && vm.state == State::Off)
            .map(|h| Problem::new(desklab_api::Code::DriverUnsupported, h.driver.message.clone()).offer(&[Action::StartSafe]));
        let problem = host.or_else(|| self.refused.get(&vm.name).cloned()).or_else(|| vm.problem.clone());
        let s = &vm.settings;
        let mut facts = DescriptionList::horizontal().columns(1).bordered(false).label_width(px(140.))
            .item("Processors", s.cpus.to_string().as_str(), 1)
            .item("Memory", gib(s.memory_mib).as_str(), 1)
            .item("Video memory", format!("up to {}", gib(s.video_memory_mib)).as_str(), 1);
        if let Some(t) = tools_text(vm) { facts = facts.item("Guest tools", t.as_str(), 1); }
        if let Some(iso) = &s.iso { facts = facts.item("Installer", iso.rsplit('/').next().unwrap_or(iso).to_owned().as_str(), 1); }
        if let Some(d) = &vm.disk {
            facts = facts.item("Disk", format!("{} GiB, of which {} GiB used", d.size_gib, d.used_gib).as_str(), 1);
            if let Some(c) = &d.checkpoint { facts = facts.item("Saved state", format!("from {}", day(c)).as_str(), 1); }
        }
        let muted = cx.theme().muted_foreground;
        v_flex().id("details").flex_1().min_w_0().h_full().overflow_y_scroll().p_6().gap_5()
            .child(h_flex().gap_3().child(Label::new(vm.name.clone()).text_xl())
                .child(tag.child(state_text(vm)))
                .when(vm.temporary, |r| r.child(Tag::warning().child("Temporary copy"))))
            .child(h_flex().gap_2().flex_wrap()
                // In a setup, the assistant says how to start it.
                .when(vm.state != State::Off || vm.setup.is_none(), |r| r.child(self.buttons(vm, cx)))
                .child(self.more(vm, cx)))
            .when_some(vm.setup.filter(|_| !vm.temporary), |d, step| d.child(self.setup(step, vm, cx)))
            .when_some(self.other(vm), |d, o| d.child(
                Label::new(format!("{} is {}. Only one can run at a time.", o.name, match o.state {
                    State::Starting => "starting", State::Stopping => "shutting down", _ => "running",
                })).text_sm().text_color(muted)))
            .when(vm.temporary, |d| d.child(
                Label::new("Everything changed in it is thrown away when it stops.").text_sm().text_color(muted)))
            .when_some(vm.progress.clone(), |d, p| d.child(Label::new(p).text_sm().text_color(muted)))
            .when_some(problem, |d, p| d.child(self.problem(&p, vm, cx)))
            .child(facts)
    }

    fn message(title: &str, text: String, cx: &App) -> AnyElement {
        v_flex().flex_1().h_full().items_center().justify_center().gap_2().p_6()
            .child(Label::new(title.to_owned()).text_lg())
            .child(Label::new(text).text_sm().text_color(cx.theme().muted_foreground)).into_any_element()
    }
}

impl Render for Manager {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.vms.iter().find(|v| Some(&v.name) == self.chosen.as_ref()).cloned();
        let main = match (chosen, &self.host) {
            _ if self.form.is_some() => self.form(self.form.as_ref().unwrap(), cx).into_any_element(),
            (Some(vm), _) => self.details(&vm, cx).into_any_element(),
            (None, Some(_)) => Self::message("No virtual machines yet", "Make one with the button on the left. You need the installer of a Linux system, an ISO file.".into(), cx),
            (None, None) => Self::message("Connecting", "Waiting for the desklab service.".into(), cx),
        };
        let mut bar = StatusBar::new();
        if let Some(h) = &self.host {
            bar = bar.left(Label::new(h.driver.message.clone()).text_xs()).right(Label::new(format!("{} GiB free", h.disk_free_gib)).text_xs());
        }
        v_flex().size_full().bg(cx.theme().background).text_color(cx.theme().foreground)
            .child(TitleBar::new().child(Label::new("desklab")))
            .when_some(self.lost.clone(), |d, p| d.child(
                Alert::warning("lost", format!("{}. Trying again.", p.message)).banner()))
            .child(h_flex().flex_1().min_h_0().w_full().items_start().child(self.list(cx)).child(main))
            .child(bar)
    }
}

#[cfg(test)]
mod tests;
