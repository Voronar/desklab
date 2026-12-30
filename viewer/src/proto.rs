//! The dlp wire format. Mirrors tools/present/dlp.h; change both together.

pub const VERSION: u32 = 1;
pub const MAX_PLANES: usize = 4;
pub const MAX_FORMATS: usize = 512;

pub const HELLO: u32 = 1;
pub const FRAME_DONE: u32 = 2;
pub const RELEASE: u32 = 3;
pub const PRESENTED: u32 = 4;
pub const OUTPUT: u32 = 5;
/// For a look at the current frame (dlp-check); this program never sends it.
#[allow(dead_code)]
pub const GLANCE: u32 = 6;
pub const IMPORT: u32 = 0x81;
pub const PRESENT: u32 = 0x82;
pub const DESTROY: u32 = 0x83;
pub const CURSOR: u32 = 0x84;

pub const DISCARDED: u32 = 0x100;
pub const REPLACED: u32 = 0x200;
pub const ZERO_COPY: u32 = 0x8;

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

struct W(Vec<u8>);
impl W {
    fn new(ty: u32) -> Self {
        let mut v = Vec::with_capacity(64);
        v.extend_from_slice(&ty.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes()); // size, patched in done()
        W(v)
    }
    fn u32(mut self, x: u32) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn u64(mut self, x: u64) -> Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn done(mut self) -> Vec<u8> {
        let n = self.0.len() as u32;
        self.0[4..8].copy_from_slice(&n.to_le_bytes());
        self.0
    }
}

pub fn hello(formats: &[(u32, u64)]) -> Vec<u8> {
    let n = formats.len().min(MAX_FORMATS);
    let mut w = W::new(HELLO).u32(VERSION).u32(n as u32);
    for &(fourcc, modifier) in &formats[..n] {
        w = w.u32(fourcc).u32(0).u64(modifier);
    }
    w.done()
}

pub fn frame_done(t_ns: u64) -> Vec<u8> {
    W::new(FRAME_DONE).u64(t_ns).done()
}

pub fn release(buffer_id: u32) -> Vec<u8> {
    W::new(RELEASE).u32(buffer_id).u32(0).done()
}

pub fn presented(seq: u64, t_ns: u64, refresh_ns: u32, flags: u32) -> Vec<u8> {
    W::new(PRESENTED).u64(seq).u64(t_ns).u32(refresh_ns).u32(flags).done()
}

pub fn output(refresh_ns: u32) -> Vec<u8> {
    W::new(OUTPUT).u32(refresh_ns).u32(0).done()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Plane {
    pub offset: u32,
    pub stride: u32,
}

#[derive(Clone, Debug)]
pub struct Import {
    pub buffer_id: u32,
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub n_planes: u32,
    pub modifier: u64,
    pub planes: [Plane; MAX_PLANES],
}

#[derive(Clone, Copy, Debug)]
pub struct Present {
    pub buffer_id: u32,
    pub seq: u64,
    pub t_submit_ns: u64,
    pub t_ready_ns: u64,
}

/// The guest's pointer; `image` (premultiplied ARGB8888, no padding) only when it is new.
#[derive(Clone, Debug)]
pub struct Cursor {
    pub visible: bool,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub screen_width: u32,
    pub screen_height: u32,
    pub image: Option<Vec<u8>>,
}

#[derive(Debug)]
pub enum Msg {
    /// From a newer producer; the version would differ if we had to know it.
    Unknown,
    Cursor(Cursor),
    Import(Import),
    Present(Present),
    Destroy(u32),
}

pub fn parse(b: &[u8]) -> Result<Msg, String> {
    if b.len() < 8 {
        return Err(format!("short message ({} bytes)", b.len()));
    }
    let ty = u32_at(b, 0);
    let size = u32_at(b, 4) as usize;
    if size != b.len() {
        return Err(format!("type {ty:#x}: size field {size}, packet {}", b.len()));
    }
    let need = |n: usize| {
        if b.len() < n {
            Err(format!("type {ty:#x}: {} bytes, need {n}", b.len()))
        } else {
            Ok(())
        }
    };
    match ty {
        IMPORT => {
            need(40 + 8 * MAX_PLANES)?;
            let mut planes = [Plane::default(); MAX_PLANES];
            for (i, p) in planes.iter_mut().enumerate() {
                p.offset = u32_at(b, 40 + 8 * i);
                p.stride = u32_at(b, 44 + 8 * i);
            }
            let n_planes = u32_at(b, 24);
            if n_planes == 0 || n_planes as usize > MAX_PLANES {
                return Err(format!("IMPORT with {n_planes} planes"));
            }
            Ok(Msg::Import(Import {
                buffer_id: u32_at(b, 8),
                fourcc: u32_at(b, 12),
                width: u32_at(b, 16),
                height: u32_at(b, 20),
                n_planes,
                modifier: u64_at(b, 32),
                planes,
            }))
        }
        CURSOR => {
            need(40)?;
            let (flags, width, height) = (u32_at(b, 8), u32_at(b, 12), u32_at(b, 16));
            let image = if flags & 2 != 0 {
                if width == 0 || height == 0 || width > 512 || height > 512 {
                    return Err(format!("CURSOR of {width}x{height}"));
                }
                let n = width as usize * height as usize * 4;
                need(40 + n)?;
                Some(b[40..40 + n].to_vec())
            } else {
                None
            };
            Ok(Msg::Cursor(Cursor {
                visible: flags & 1 != 0, width, height, x: u32_at(b, 20) as i32, y: u32_at(b, 24) as i32,
                screen_width: u32_at(b, 28), screen_height: u32_at(b, 32), image,
            }))
        }
        PRESENT => {
            need(40)?;
            Ok(Msg::Present(Present {
                buffer_id: u32_at(b, 8),
                seq: u64_at(b, 16),
                t_submit_ns: u64_at(b, 24),
                t_ready_ns: u64_at(b, 32),
            }))
        }
        DESTROY => {
            need(16)?;
            Ok(Msg::Destroy(u32_at(b, 8)))
        }
        _ => Ok(Msg::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_match_dlp_h() {
        // sizeof in dlp.h: hello 16 + 16n, frame_done 16, release 16, presented 32, output 16
        assert_eq!(hello(&[(1, 2)]).len(), 32);
        assert_eq!(frame_done(0).len(), 16);
        assert_eq!(release(0).len(), 16);
        assert_eq!(presented(0, 0, 0, 0).len(), 32);
        assert_eq!(output(0).len(), 16);
    }
}
