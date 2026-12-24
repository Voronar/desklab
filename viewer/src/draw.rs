//! Just enough drawing for the window's bar and menus: rounded boxes, lines and text, in
//! memory. Positions and sizes are in the desktop's units; `scale` makes them pixels.

use ab_glyph::{Font as _, FontVec, ScaleFont as _};

/// The desktop's own sans-serif font, or none: then there are only the buttons.
pub struct Font(Option<FontVec>);

impl Font {
    pub fn system() -> Font {
        let found = std::process::Command::new("fc-match").args(["-f", "%{file}\n%{index}", "sans"]).output().ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.split_once('\n').map(|(f, i)| (f.to_owned(), i.trim().parse::<u32>().unwrap_or(0) & 0xffff)));
        let usual = ["noto/NotoSans-Regular.ttf", "dejavu/DejaVuSans.ttf"].map(|f| (format!("/usr/share/fonts/truetype/{f}"), 0));
        let font = found.into_iter().chain(usual)
            .find_map(|(file, i)| FontVec::try_from_vec_and_index(std::fs::read(file).ok()?, i).ok());
        if font.is_none() {
            eprintln!("viewer: no usable font (is fontconfig installed?); the bar has no text");
        }
        Font(font)
    }

    #[cfg(test)]
    pub fn none() -> Font {
        Font(None)
    }

    /// Calls `each` with every glyph and where it starts; returns the width of it all.
    fn walk(&self, text: &str, size: f32, mut each: impl FnMut(&FontVec, ab_glyph::Glyph)) -> f32 {
        // Without a font: a guess, so that the layout still makes sense.
        let Some(font) = &self.0 else { return text.chars().count() as f32 * size * 0.55 };
        // The crate's points are 1/72 of an inch at 96 dots per inch.
        let scale = font.pt_to_px_scale(size * 0.75).unwrap_or(size.into());
        let f = font.as_scaled(scale);
        let (mut x, mut last) = (0.0, None);
        for c in text.chars() {
            let id = f.glyph_id(c);
            x += last.map_or(0.0, |l| f.kern(l, id));
            each(font, id.with_scale_and_position(scale, ab_glyph::point(x, 0.0)));
            x += f.h_advance(id);
            last = Some(id);
        }
        x
    }

    pub fn width(&self, text: &str, size: f32) -> f32 {
        self.walk(text, size, |_, _| {})
    }

    /// `text`, or as much of it as fits in `room` with an ellipsis.
    pub fn cut(&self, text: &str, size: f32, room: f32) -> String {
        if self.width(text, size) <= room {
            return text.to_owned();
        }
        let mut s = text.to_owned();
        while s.pop().is_some() {
            let short = format!("{}…", s.trim_end());
            if !s.is_empty() && self.width(&short, size) <= room {
                return short;
            }
        }
        s
    }
}

pub struct Image {
    pub w: i32,
    pub h: i32,
    /// Premultiplied, as wl_shm's Argb8888.
    pub px: Vec<u8>,
    scale: f32,
}

impl Image {
    /// See-through, `w` x `h` of the desktop's units.
    pub fn new(w: i32, h: i32, scale: f64) -> Image {
        let p = |v: i32| ((v as f64 * scale).round() as i32).max(1);
        Image { w: p(w), h: p(h), px: vec![0; p(w) as usize * p(h) as usize * 4], scale: scale as f32 }
    }

    fn blend(&mut self, x: i32, y: i32, color: u32, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let a = a.min(1.0);
        let i = (y as usize * self.w as usize + x as usize) * 4;
        for (p, c) in self.px[i..i + 4].iter_mut().zip([color as u8, (color >> 8) as u8, (color >> 16) as u8, 255]) {
            *p = (c as f32 * a + *p as f32 * (1.0 - a)).round() as u8;
        }
    }

    /// Fills where `distance` to the shape's edge is negative, inside this box, with smooth edges.
    fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), color: u32, distance: impl Fn(f32, f32) -> f32) {
        let s = self.scale;
        for y in ((y0 - 1.0) * s) as i32..=((y1 + 1.0) * s) as i32 {
            for x in ((x0 - 1.0) * s) as i32..=((x1 + 1.0) * s) as i32 {
                let d = distance((x as f32 + 0.5) / s, (y as f32 + 0.5) / s) * s;
                self.blend(x, y, color, 0.5 - d);
            }
        }
    }

    pub fn rounded(&mut self, (x, y, w, h): (f32, f32, f32, f32), r: f32, color: u32) {
        self.shape((x, y, x + w, y + h), color, |px, py| to_box((px, py), (x, y, w, h), r));
    }

    /// The outline of a box, `t` thick, inside it.
    pub fn outline(&mut self, (x, y, w, h): (f32, f32, f32, f32), r: f32, t: f32, color: u32) {
        self.shape((x, y, x + w, y + h), color, |px, py| {
            let d = to_box((px, py), (x, y, w, h), r);
            d.max(-d - t)
        });
    }

    pub fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, color: u32) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        self.shape((ax.min(bx) - t, ay.min(by) - t, ax.max(bx) + t, ay.max(by) + t), color, |x, y| {
            let k = (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0);
            (x - ax - k * dx).hypot(y - ay - k * dy) - t / 2.0
        });
    }

    /// Text from `x`, its capitals centred on `mid`.
    pub fn text(&mut self, font: &Font, text: &str, x: f32, mid: f32, size: f32, color: u32) {
        let s = self.scale;
        // Capitals are about 0.7 of the size high. Whole pixels keep the baseline sharp.
        let (left, base) = ((x * s).round(), ((mid + size * 0.35) * s).round());
        font.walk(text, size * s, |f, mut g| {
            g.position.x += left;
            g.position.y += base;
            if let Some(o) = f.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, a| self.blend(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, color, a));
            }
        });
    }
}

/// Distance from a point to the edge of a box with round corners, negative inside.
fn to_box((px, py): (f32, f32), (x, y, w, h): (f32, f32, f32, f32), r: f32) -> f32 {
    let (qx, qy) = ((px - x - w / 2.0).abs() - w / 2.0 + r, (py - y - h / 2.0).abs() - h / 2.0 + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(i: &Image, x: i32, y: i32) -> u8 {
        i.px[((y * i.w + x) * 4 + 3) as usize]
    }

    #[test]
    fn boxes_are_sharp_and_corners_round() {
        for scale in [1.0, 1.25, 2.0] {
            let mut i = Image::new(40, 20, scale);
            i.rounded((0.0, 0.0, 40.0, 20.0), 8.0, 0xffffff);
            assert_eq!(alpha(&i, 0, 0), 0, "the corner is outside, at {scale}");
            assert_eq!(alpha(&i, i.w / 2, 0), 255, "the edge is full, at {scale}");
            assert_eq!(alpha(&i, i.w - 1, i.h / 2), 255);
        }
    }

    #[test]
    fn long_text_is_cut() {
        let f = Font::none();
        assert_eq!(f.cut("fedora", 10.0, 100.0), "fedora");
        assert_eq!(f.cut("fedora-gnome", 10.0, 40.0), "fedora…");
        assert_eq!(f.cut("fedora", 10.0, 3.0), "");
    }
}
