//! The window's top bar: menus, the VM's name, and the buttons to minimize, maximize and
//! close. What is where, what a click means, and how it looks; src/window.rs puts it on the
//! screen and carries out the actions.
//!
//! Sizes, icons, colours and the buttons' places are those of the manager's title bar (GPUI
//! Kit's), so that the two look like one program. Light or dark and the buttons' order are
//! the desktop's choice (src/desktop.rs).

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
const LEFT: i32 = 12; // before buttons on the left; the corner's rounding doesn't reach them
const GAP: i32 = 6; // before the first menu's name

struct Theme {
    back: u32,
    menu: u32,
    rim: u32,
    hover: u32,
    fore: u32,
    dim: u32,
    red: u32,
    on_red: u32,
}

const DARK: Theme = Theme {
    back: 0x171717, menu: 0x0a0a0a, rim: 0x262626, hover: 0x292929, fore: 0xfafafa, dim: 0xa1a1a1,
    red: 0xc9372c, on_red: 0xfafafa,
};
const LIGHT: Theme = Theme {
    back: 0xf8f8f8, menu: 0xffffff, rim: 0xe5e5e5, hover: 0xe5e5e5, fore: 0x0a0a0a, dim: 0x737373,
    red: 0xef4444, on_red: 0xfafafa,
};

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

/// The window buttons on each side, from left to right.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Buttons {
    left: [Option<Action>; 3],
    right: [Option<Action>; 3],
}

impl Default for Buttons {
    fn default() -> Buttons {
        Buttons { left: [None; 3], right: [Some(Action::Minimize), Some(Action::Maximize), Some(Action::Close)] }
    }
}

impl Buttons {
    /// GNOME's button-layout, such as "close,minimize:maximize", read as GPUI does: names we
    /// don't have (appmenu) are left out, and if there are no others it is the usual layout.
    pub fn parse(layout: &str) -> Buttons {
        let (left, right) = layout.split_once(':').unwrap_or(("", layout));
        let (mut seen, mut unknown) = (Vec::new(), false);
        let mut side = |names: &str| {
            let (mut out, mut n) = ([None; 3], 0);
            for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                let a = match name {
                    "minimize" => Action::Minimize,
                    "maximize" => Action::Maximize,
                    "close" => Action::Close,
                    _ => { unknown = true; continue }
                };
                if !seen.contains(&a) {
                    seen.push(a);
                    out[n] = Some(a);
                    n += 1;
                }
            }
            out
        };
        let b = Buttons { left: side(left), right: side(right) };
        if unknown && seen.is_empty() { Buttons::default() } else { b }
    }

    /// How much of the bar's width they take on the left and on the right.
    fn room(&self) -> (i32, i32) {
        let width = |side: &[Option<Action>; 3]| side.iter().flatten().count() as i32 * BUTTON;
        let (left, right) = (width(&self.left), width(&self.right));
        (if left > 0 { LEFT + left } else { 0 }, right)
    }

    /// Each with its left edge in a bar of this width.
    fn places(self, width: i32) -> impl Iterator<Item = (Action, i32)> {
        let from = |x: i32, side: [Option<Action>; 3]| {
            side.into_iter().flatten().enumerate().map(move |(i, a)| (a, x + i as i32 * BUTTON))
        };
        from(LEFT, self.left).chain(from(width - self.room().1, self.right))
    }
}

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
    pub light: bool,
    pub buttons: Buttons,
}

/// Everything the picture of the bar and the menu depends on.
pub type Key = (Look, Option<usize>, Option<Target>, Option<usize>);

pub struct Bar {
    font: Font,
    title: String,
    /// Where each menu's name starts and where the last one ends, after the buttons on the left.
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
        let mut names = vec![GAP];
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

    /// Where a menu's name starts; the one after the last: where that ends.
    fn name_x(&self, i: usize) -> i32 {
        self.look.buttons.room().0 + self.names[i]
    }

    pub fn bar_at(&self, x: f64) -> Target {
        let x = x.floor() as i32;
        if let Some((a, _)) = self.look.buttons.places(self.look.width).find(|&(_, left)| (left..left + BUTTON).contains(&x)) {
            return Target::Button(a);
        }
        match (0..MENUS.len()).find(|&i| (self.name_x(i)..self.name_x(i + 1)).contains(&x)) {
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
        Some((self.name_x(m).min(self.look.width - w).max(0), HEIGHT, w, h))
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

    fn theme(&self) -> &'static Theme {
        if self.look.light { &LIGHT } else { &DARK }
    }

    pub fn draw(&self) -> Image {
        let (l, th) = (&self.look, self.theme());
        let mut im = Image::new(l.width, HEIGHT, l.scale);
        let (w, h, mid) = (l.width as f32, HEIGHT as f32, HEIGHT as f32 / 2.0);
        // Only the top corners are round, and only when nothing is next to them.
        let square = l.maximized || l.fullscreen || l.tiled;
        if square {
            im.rounded((0.0, 0.0, w, h), 0.0, th.back);
        } else {
            im.rounded((0.0, 0.0, w, h + ROUND), ROUND, th.back);
        }
        let fore = if l.active { th.fore } else { th.dim };
        for (i, (name, _)) in MENUS.iter().enumerate() {
            let (x, end) = (self.name_x(i) as f32, self.name_x(i + 1) as f32);
            if self.open == Some(i) || self.over == Some(Target::Menu(i)) {
                im.rounded((x + 1.0, 5.0, end - x - 2.0, h - 10.0), 5.0, th.hover);
            }
            im.text(&self.font, name, x + PAD as f32, mid, TEXT, fore);
        }
        // The name in the middle of the window, or of what the menus and buttons leave of it.
        let (from, to) = (self.name_x(MENUS.len()) as f32 + 12.0, (l.width - l.buttons.room().1) as f32 - 12.0);
        let title = self.font.cut(&self.title, TEXT, to - from);
        let tw = self.font.width(&title, TEXT);
        im.text(&self.font, &title, ((w - tw) / 2.0).min(to - tw).max(from), mid, TEXT, fore);
        for (a, x) in l.buttons.places(l.width) {
            let (left, c) = (x as f32, x as f32 + BUTTON as f32 / 2.0);
            let (back, on) = if a == Action::Close { (th.red, th.on_red) } else { (th.hover, th.fore) };
            let over = self.over == Some(Target::Button(a));
            if over && x + BUTTON == l.width && !square {
                // As round as the window's corner, which it reaches: drawn past the other three.
                im.rounded((left, 0.0, BUTTON as f32, h + ROUND), ROUND, back);
                im.rounded((left, 0.0, ROUND, h), 0.0, back);
            } else if over {
                im.rounded((left, 0.0, BUTTON as f32, h), 0.0, back);
            }
            let color = if over { on } else { fore };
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
        let th = self.theme();
        let mut im = Image::new(w, h, self.look.scale);
        let (w, h) = (w as f32, h as f32);
        im.rounded((0.0, 0.0, w, h), 7.0, th.menu);
        im.outline((0.0, 0.0, w, h), 7.0, 1.0, th.rim);
        for (i, it, top, ih) in self.rows() {
            let mid = top as f32 + ih as f32 / 2.0;
            let Some(it) = it else {
                im.rounded((8.0, top as f32 + 4.0, w - 16.0, 1.0), 0.0, th.rim);
                continue;
            };
            let armed = self.armed == Some(i);
            if armed || self.over == Some(Target::Item(i)) {
                im.rounded((EDGE as f32, top as f32, w - 2.0 * EDGE as f32, ih as f32), 5.0, if armed { th.red } else { th.hover });
            }
            let color = if armed { th.on_red } else if self.can(it.action) { th.fore } else { th.dim };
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
                im.text(&self.font, it.hint, w - 16.0 - self.font.width(it.hint, TEXT), mid, TEXT, th.dim);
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
    fn layouts_are_read_as_the_manager_does() {
        use Action::{Close, Maximize, Minimize};
        let side = |l: &[Action]| std::array::from_fn(|i| l.get(i).copied());
        for (layout, left, right) in [
            (":minimize,maximize,close", &[][..], &[Minimize, Maximize, Close][..]),
            ("close,minimize,maximize:", &[Close, Minimize, Maximize], &[]),
            ("appmenu:close", &[], &[Close]),
            ("close , icon : maximize", &[Close], &[Maximize]),
            ("close:minimize,close,minimize", &[Close], &[Minimize]), // each only once
            ("minimize,close", &[], &[Minimize, Close]),              // no colon: the right side
            (":", &[], &[]),                                          // none, as asked
            ("appmenu:", &[], &[Minimize, Maximize, Close]),          // nothing that we know
        ] {
            assert_eq!(Buttons::parse(layout), Buttons { left: side(left), right: side(right) }, "{layout:?}");
        }
    }

    #[test]
    fn buttons_on_the_left_move_the_menus() {
        let mut b = bar();
        b.look.buttons = Buttons::parse("close,minimize,maximize:");
        let (left, w) = (LEFT as f64, BUTTON as f64);
        assert_eq!(b.bar_at(left - 0.1), Target::Title);
        assert_eq!(b.bar_at(left), Target::Button(Action::Close));
        assert_eq!(b.bar_at(left + w), Target::Button(Action::Minimize));
        assert_eq!(b.bar_at(left + 3.0 * w - 0.1), Target::Button(Action::Maximize));
        assert_eq!(b.bar_at(left + 3.0 * w), Target::Title);
        assert_eq!(b.bar_at(left + 3.0 * w + GAP as f64), Target::Menu(0));
        assert_eq!(b.bar_at(799.9), Target::Title);
        click(&mut b, Target::Menu(1));
        assert_eq!(b.menu_place().unwrap().0, b.name_x(1), "a menu opens below its name");
    }

    #[test]
    fn missing_buttons_leave_their_place_to_the_title() {
        let mut b = bar();
        b.look.buttons = Buttons::parse("appmenu:close");
        assert_eq!(b.bar_at(799.9), Target::Button(Action::Close));
        assert_eq!(b.bar_at(799.0 - BUTTON as f64), Target::Title);
        b.look.buttons = Buttons::parse("close:maximize");
        assert_eq!(b.bar_at(LEFT as f64), Target::Button(Action::Close));
        assert_eq!(b.bar_at(799.9), Target::Button(Action::Maximize));
    }

    #[test]
    fn the_picture_follows_theme_and_layout() {
        let mut b = bar();
        let px = |b: &Bar, x: i32| {
            let (im, i) = (b.draw(), ((3 * 800 + x) * 4) as usize);
            u32::from_le_bytes(im.px[i..i + 4].try_into().unwrap()) & 0xffffff
        };
        b.hover(Some(Target::Button(Action::Close)));
        let dark = b.key();
        assert_eq!((px(&b, 600), px(&b, 780)), (DARK.back, DARK.red));
        b.look.light = true;
        assert!(b.key() != dark, "it is drawn again");
        assert_eq!((px(&b, 600), px(&b, 780)), (LIGHT.back, LIGHT.red));
        b.look.buttons = Buttons::parse("close:");
        assert_eq!((px(&b, LEFT + 5), px(&b, 780)), (LIGHT.red, LIGHT.back));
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
        for layout in [":minimize,maximize,close", "close,minimize,maximize:"] {
            b.look.buttons = Buttons::parse(layout);
            for m in 0..MENUS.len() {
                b.open = Some(m);
                let (x, y, w, h) = b.menu_place().unwrap();
                assert!(x + w <= crate::window::MIN.0 && y + h <= crate::window::MIN.1 + HEIGHT, "{m}: {w}x{h}");
            }
        }
    }
}
