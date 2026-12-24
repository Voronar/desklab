//! The window's top bar: menus, the VM's name, and the buttons to minimize, maximize and
//! close. What is where, what a click means, and how it looks; src/window.rs puts it on the
//! screen and carries out the actions.
//!
//! Sizes, icons and colours are those of the manager's title bar (GPUI Kit's, dark theme),
//! so that the two look like one program.

use crate::draw::{Font, Image};

pub const HEIGHT: i32 = 34;
const BUTTON: i32 = HEIGHT;
const TEXT: f32 = 13.5;
const PAD: i32 = 10; // on both sides of a menu's name
const ITEM: i32 = 28;
const LINE: i32 = 9;
const EDGE: i32 = 5; // above the first item and below the last
const CHECK: i32 = 28; // left of an item's text
const ROUND: f32 = 10.0;

const BACK: u32 = 0x171717;
const MENU: u32 = 0x0a0a0a;
const RIM: u32 = 0x262626;
const HOVER: u32 = 0x292929;
const FORE: u32 = 0xfafafa;
const DIM: u32 = 0xa1a1a1;
const RED: u32 = 0xc9372c;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Minimize,
    Maximize,
    Close,
    ShutDown,
    Reset,
    CutPower,
    FullScreen,
    ActualSize,
    /// Who gets Super, Alt+Tab and the like: the guest or the host's desktop.
    Shortcuts,
    /// Presses these keys (Linux key codes) in the guest.
    Keys(&'static [u32]),
}

struct Item {
    label: &'static str,
    hint: &'static str,
    action: Action,
    /// What it says after a first click, if one isn't enough.
    confirm: Option<&'static str>,
}

const fn item(label: &'static str, hint: &'static str, action: Action) -> Option<Item> {
    Some(Item { label, hint, action, confirm: None })
}
const fn careful(label: &'static str, confirm: &'static str, action: Action) -> Option<Item> {
    Some(Item { label, hint: "", action, confirm: Some(confirm) })
}

/// None is a line between two groups.
const MENUS: [(&str, &[Option<Item>]); 3] = [
    ("Machine", &[
        item("Shut down", "", Action::ShutDown),
        careful("Reset", "Click again to reset it", Action::Reset),
        careful("Cut power", "Click again to cut the power", Action::CutPower),
        None,
        item("Close window", "keeps running", Action::Close),
    ]),
    ("View", &[
        item("Full screen", "Right Ctrl + F", Action::FullScreen),
        item("Actual size", "", Action::ActualSize),
    ]),
    ("Keys", &[
        item("Shortcuts go to the guest", "Right Ctrl", Action::Shortcuts),
        None,
        item("Ctrl + Alt + Delete", "", Action::Keys(&[29, 56, 111])),
        item("Ctrl + Alt + F1", "", Action::Keys(&[29, 56, 59])),
        item("Ctrl + Alt + F2", "", Action::Keys(&[29, 56, 60])),
        item("Ctrl + Alt + F3", "", Action::Keys(&[29, 56, 61])),
    ]),
];

const BUTTONS: [Action; 3] = [Action::Minimize, Action::Maximize, Action::Close];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Title,
    Menu(usize),
    Button(Action),
    Item(usize),
}

/// What the window and the guest are like now.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub width: i32,
    pub scale: f64,
    pub maximized: bool,
    pub fullscreen: bool,
    pub tiled: bool,
    pub active: bool,
    /// Shortcuts go to the guest.
    pub shortcuts: bool,
    /// QEMU listens to us.
    pub control: bool,
}

/// Everything the picture of the bar and the menu depends on.
pub type Key = (Look, Option<usize>, Option<Target>, Option<usize>);

pub struct Bar {
    font: Font,
    title: String,
    /// Where each menu's name starts, and where the last one ends.
    names: Vec<i32>,
    pub look: Look,
    open: Option<usize>,
    over: Option<Target>,
    pressed: Option<Target>,
    /// The item that waits for its second click.
    armed: Option<usize>,
}

impl Bar {
    pub fn new(font: Font, title: &str) -> Bar {
        let mut names = vec![6];
        for (name, _) in &MENUS {
            names.push(names.last().unwrap() + font.width(name, TEXT).ceil() as i32 + 2 * PAD);
        }
        Bar { font, title: title.to_owned(), names, look: Look::default(), open: None, over: None, pressed: None, armed: None }
    }

    pub fn key(&self) -> Key {
        (self.look, self.open, self.over, self.armed)
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    // --- what is where

    pub fn bar_at(&self, x: f64) -> Target {
        let x = x.floor() as i32;
        let b = (self.look.width - x - 1).div_euclid(BUTTON);
        if (0..3).contains(&b) {
            return Target::Button(BUTTONS[2 - b as usize]);
        }
        match (0..MENUS.len()).find(|&i| (self.names[i]..self.names[i + 1]).contains(&x)) {
            Some(i) => Target::Menu(i),
            None => Target::Title,
        }
    }

    /// The open menu's items with their tops and heights.
    fn rows(&self) -> impl Iterator<Item = (usize, &'static Option<Item>, i32, i32)> {
        let items = self.open.map_or(&[][..], |m| MENUS[m].1);
        items.iter().enumerate().scan(EDGE, |y, (i, it)| {
            let (top, h) = (*y, if it.is_some() { ITEM } else { LINE });
            *y += h;
            Some((i, it, top, h))
        })
    }

    fn item(&self, i: usize) -> Option<&'static Item> {
        MENUS[self.open?].1.get(i)?.as_ref()
    }

    pub fn menu_at(&self, y: f64) -> Option<Target> {
        let (i, ..) = self.rows().find(|&(_, it, top, h)| it.is_some() && (top..top + h).contains(&(y.floor() as i32)))?;
        self.can(self.item(i)?.action).then_some(Target::Item(i))
    }

    /// Where the open menu goes, from the bar's top left corner, and its size.
    pub fn menu_place(&self) -> Option<(i32, i32, i32, i32)> {
        let m = self.open?;
        let wide = |s: &str| self.font.width(s, TEXT).ceil() as i32;
        let w = MENUS[m].1.iter().flatten()
            .map(|i| (wide(i.label) + if i.hint.is_empty() { 0 } else { 28 + wide(i.hint) }).max(i.confirm.map_or(0, wide)))
            .max().unwrap_or(0) + CHECK + 16;
        let h = self.rows().last().map_or(0, |(_, _, top, h)| top + h) + EDGE;
        Some((self.names[m].min(self.look.width - w).max(0), HEIGHT, w, h))
    }

    fn can(&self, a: Action) -> bool {
        match a {
            Action::ShutDown | Action::Reset | Action::CutPower | Action::Shortcuts | Action::Keys(_) => self.look.control,
            Action::ActualSize => !(self.look.maximized || self.look.fullscreen || self.look.tiled),
            _ => true,
        }
    }

    // --- pointer and keys

    pub fn hover(&mut self, t: Option<Target>) {
        if t != self.over && matches!(t, Some(Target::Item(_) | Target::Menu(_))) {
            self.armed = None;
        }
        self.over = t;
        // With one menu open, the next one opens by going there.
        if let (Some(_), Some(Target::Menu(m))) = (self.open, t) {
            self.open = Some(m);
        }
    }

    pub fn close(&mut self) {
        (self.open, self.armed, self.pressed) = (None, None, None);
        if let Some(Target::Item(_)) = self.over {
            self.over = None;
        }
    }

    /// The left button went down where the pointer is. True: on the title, with nothing to close.
    pub fn press(&mut self) -> bool {
        let was_open = self.open;
        match self.over {
            Some(Target::Menu(m)) => {
                self.close();
                self.open = (was_open != Some(m)).then_some(m);
            }
            Some(Target::Title) => {
                self.close();
                return was_open.is_none();
            }
            t => {
                if let Some(Target::Button(_)) = t {
                    self.close();
                }
                self.pressed = t;
            }
        }
        false
    }

    pub fn release(&mut self) -> Option<Action> {
        let t = self.pressed.take().filter(|&t| Some(t) == self.over)?;
        match t {
            Target::Button(a) => Some(a),
            Target::Item(i) => self.choose(i),
            _ => None,
        }
    }

    fn choose(&mut self, i: usize) -> Option<Action> {
        let it = self.item(i).filter(|it| self.can(it.action))?;
        if it.confirm.is_some() && self.armed != Some(i) {
            self.armed = Some(i);
            return None;
        }
        self.close();
        Some(it.action)
    }

    /// A key while a menu is open; the guest doesn't get it.
    pub fn press_key(&mut self, code: u32) -> Option<Action> {
        let Some(m) = self.open else { return None };
        let on = match self.over { Some(Target::Item(i)) => Some(i), _ => None };
        match code {
            1 => self.close(),
            28 | 57 | 96 => return on.and_then(|i| self.choose(i)),
            105 | 106 => {
                let n = MENUS.len();
                self.close();
                self.open = Some((m + if code == 106 { 1 } else { n - 1 }) % n);
            }
            103 | 108 => {
                let can: Vec<usize> = self.rows().filter(|(_, it, ..)| it.as_ref().is_some_and(|it| self.can(it.action)))
                    .map(|(i, ..)| i).collect();
                let next = if code == 108 { can.iter().find(|&&i| on.is_none_or(|o| i > o)).or(can.first()) }
                           else { can.iter().rev().find(|&&i| on.is_none_or(|o| i < o)).or(can.last()) };
                self.armed = None;
                self.over = next.map(|&i| Target::Item(i));
            }
            _ => {}
        }
        None
    }

    // --- looks

    pub fn draw(&self) -> Image {
        let l = &self.look;
        let mut im = Image::new(l.width, HEIGHT, l.scale);
        let (w, h, mid) = (l.width as f32, HEIGHT as f32, HEIGHT as f32 / 2.0);
        // Only the top corners are round, and only when nothing is next to them.
        let square = l.maximized || l.fullscreen || l.tiled;
        if square {
            im.rounded((0.0, 0.0, w, h), 0.0, BACK);
        } else {
            im.rounded((0.0, 0.0, w, h + ROUND), ROUND, BACK);
        }
        let fore = if l.active { FORE } else { DIM };
        for (i, (name, _)) in MENUS.iter().enumerate() {
            let (x, end) = (self.names[i] as f32, self.names[i + 1] as f32);
            if self.open == Some(i) || self.over == Some(Target::Menu(i)) {
                im.rounded((x + 1.0, 5.0, end - x - 2.0, h - 10.0), 5.0, HOVER);
            }
            im.text(&self.font, name, x + PAD as f32, mid, TEXT, fore);
        }
        // The name in the middle of the window, or of what the menus and buttons leave of it.
        let (from, to) = (*self.names.last().unwrap() as f32 + 12.0, w - 3.0 * BUTTON as f32 - 12.0);
        let title = self.font.cut(&self.title, TEXT, to - from);
        let tw = self.font.width(&title, TEXT);
        im.text(&self.font, &title, ((w - tw) / 2.0).min(to - tw).max(from), mid, TEXT, fore);
        for (i, a) in BUTTONS.into_iter().enumerate() {
            let left = w - (3 - i) as f32 * BUTTON as f32;
            let c = left + BUTTON as f32 / 2.0;
            let over = self.over == Some(Target::Button(a));
            if over {
                let back = if a == Action::Close { RED } else { HOVER };
                if a == Action::Close && !square {
                    // As round as the window's corner, which it reaches: drawn past the
                    // other three.
                    im.rounded((left, 0.0, BUTTON as f32, h + ROUND), ROUND, back);
                    im.rounded((left, 0.0, ROUND, h), 0.0, back);
                } else {
                    im.rounded((left, 0.0, BUTTON as f32, h), 0.0, back);
                }
            }
            let color = if over { FORE } else { fore };
            let (r, t) = (4.67, 0.95);
            match a {
                Action::Minimize => im.line((c - r, mid - 0.5), (c + r, mid - 0.5), t, color),
                Action::Close => {
                    im.line((c - r, mid - r), (c + r, mid + r), t, color);
                    im.line((c - r, mid + r), (c + r, mid - r), t, color);
                }
                _ if l.maximized || l.fullscreen => {
                    // Two windows, one behind the other: back to its own size.
                    im.outline((c - r, mid - 2.8, 7.47, 7.47), 1.4, t, color);
                    im.line((c - 2.2, mid - 4.2), (c + 2.2, mid - 4.2), t, color);
                    im.line((c + 2.2, mid - 4.2), (c + 4.2, mid - 2.2), t, color);
                    im.line((c + 4.2, mid - 2.2), (c + 4.2, mid + 2.2), t, color);
                }
                _ => im.outline((c - r, mid - r, 2.0 * r, 2.0 * r), 1.4, t, color),
            }
        }
        im
    }

    pub fn draw_menu(&self) -> Option<Image> {
        let (_, _, w, h) = self.menu_place()?;
        let mut im = Image::new(w, h, self.look.scale);
        let (w, h) = (w as f32, h as f32);
        im.rounded((0.0, 0.0, w, h), 7.0, MENU);
        im.outline((0.0, 0.0, w, h), 7.0, 1.0, RIM);
        for (i, it, top, ih) in self.rows() {
            let mid = top as f32 + ih as f32 / 2.0;
            let Some(it) = it else {
                im.rounded((8.0, top as f32 + 4.0, w - 16.0, 1.0), 0.0, RIM);
                continue;
            };
            let armed = self.armed == Some(i);
            if armed || self.over == Some(Target::Item(i)) {
                im.rounded((EDGE as f32, top as f32, w - 2.0 * EDGE as f32, ih as f32), 5.0, if armed { RED } else { HOVER });
            }
            let color = if self.can(it.action) { FORE } else { DIM };
            let on = match it.action {
                Action::Shortcuts => self.look.shortcuts,
                Action::FullScreen => self.look.fullscreen,
                _ => false,
            };
            if on {
                im.line((12.0, mid), (15.0, mid + 3.5), 1.6, color);
                im.line((15.0, mid + 3.5), (21.0, mid - 4.0), 1.6, color);
            }
            let label = if armed { it.confirm.unwrap_or(it.label) } else { it.label };
            im.text(&self.font, label, CHECK as f32, mid, TEXT, color);
            if !armed {
                im.text(&self.font, it.hint, w - 16.0 - self.font.width(it.hint, TEXT), mid, TEXT, DIM);
            }
        }
        Some(im)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> Bar {
        let mut b = Bar::new(Font::none(), "fedora");
        b.look = Look { width: 800, scale: 1.0, control: true, active: true, shortcuts: true, ..Look::default() };
        b
    }

    fn click(b: &mut Bar, t: Target) -> Option<Action> {
        b.hover(Some(t));
        b.press();
        b.release()
    }

    #[test]
    fn buttons_are_on_the_right() {
        let b = bar();
        assert_eq!(b.bar_at(799.9), Target::Button(Action::Close));
        assert_eq!(b.bar_at(799.0 - BUTTON as f64), Target::Button(Action::Maximize));
        assert_eq!(b.bar_at(799.0 - 2.0 * BUTTON as f64), Target::Button(Action::Minimize));
        assert_eq!(b.bar_at(799.0 - 3.0 * BUTTON as f64), Target::Title);
        assert_eq!(b.bar_at(7.0), Target::Menu(0));
        assert_eq!(b.bar_at(0.0), Target::Title);
    }

    #[test]
    fn a_button_acts_when_let_go_on_it() {
        let mut b = bar();
        assert_eq!(click(&mut b, Target::Button(Action::Close)), Some(Action::Close));
        b.press();
        b.hover(None);
        assert_eq!(b.release(), None);
    }

    #[test]
    fn menus_open_switch_and_close() {
        let mut b = bar();
        click(&mut b, Target::Menu(0));
        assert_eq!(b.open, Some(0));
        b.hover(Some(Target::Menu(1)));
        assert_eq!(b.open, Some(1));
        assert_eq!(b.menu_at(EDGE as f64 + 1.0), Some(Target::Item(0)));
        assert_eq!(b.menu_at(1.0), None);
        assert_eq!(click(&mut b, Target::Item(0)), Some(Action::FullScreen));
        assert!(!b.is_open());
        click(&mut b, Target::Menu(1));
        click(&mut b, Target::Menu(1));
        assert!(!b.is_open());
    }

    #[test]
    fn cutting_the_power_takes_two_clicks() {
        let mut b = bar();
        click(&mut b, Target::Menu(0));
        assert_eq!(click(&mut b, Target::Item(2)), None);
        assert_eq!(click(&mut b, Target::Item(1)), None, "the other one starts over");
        assert_eq!(click(&mut b, Target::Item(2)), None);
        assert_eq!(click(&mut b, Target::Item(2)), Some(Action::CutPower));
    }

    #[test]
    fn without_qemu_only_the_window_can_be_changed() {
        let mut b = bar();
        b.look.control = false;
        click(&mut b, Target::Menu(0));
        assert_eq!(b.menu_at((EDGE + 1) as f64), None);
        b.press_key(108); // down: the first that can be chosen
        assert_eq!(b.press_key(28), Some(Action::Close));
    }

    #[test]
    fn keys_walk_the_menu() {
        let mut b = bar();
        click(&mut b, Target::Menu(0));
        b.press_key(103); // up: the last one
        assert_eq!(b.over, Some(Target::Item(4)));
        b.press_key(103); // over the line
        assert_eq!(b.over, Some(Target::Item(2)));
        b.press_key(105); // left: around to the last menu
        assert_eq!(b.open, Some(2));
        b.press_key(1);
        assert!(!b.is_open());
    }

    #[test]
    fn every_menu_fits_the_smallest_window() {
        let mut b = Bar::new(Font::none(), "fedora");
        b.look.width = crate::window::MIN.0;
        for m in 0..MENUS.len() {
            b.open = Some(m);
            let (x, y, w, h) = b.menu_place().unwrap();
            assert!(x + w <= crate::window::MIN.0 && y + h <= crate::window::MIN.1 + HEIGHT, "{m}: {w}x{h}");
        }
    }
}
