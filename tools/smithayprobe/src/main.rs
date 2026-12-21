//! Mirrors cosmic-comp's `init_egl` (src/backend/kms/device.rs) and the start
//! of `Device::new`: GBM on the node, EGL display, EGL device, a high-priority
//! context, then a GlowRenderer. Prints every step and the full error chain.
use smithay::backend::allocator::gbm::GbmDevice;
use smithay::backend::drm::{DrmDevice, DrmDeviceFd};
use smithay::backend::egl::context::ContextPriority;
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::renderer::glow::GlowRenderer;
use smithay::utils::DeviceFd;
use std::error::Error;
use std::os::fd::OwnedFd;

fn chain(e: &dyn Error) -> String {
    let mut s = format!("{e}");
    let mut cur = e.source();
    while let Some(c) = cur {
        s += &format!(" <- {c}");
        cur = c.source();
    }
    s + &format!(" [{e:?}]")
}

fn main() {
    tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or("debug".into())).init();
    let path = std::env::args().nth(1).unwrap_or("/dev/dri/card0".into());
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&path).expect("open");
    let fd = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
    match DrmDevice::new(fd.clone(), false) {
        Ok(_) => println!("smithayprobe: DrmDevice ok"),
        Err(e) => println!("smithayprobe: DrmDevice FAILED: {}", chain(&e)),
    }
    let gbm = match GbmDevice::new(fd) {
        Ok(g) => { println!("smithayprobe: GbmDevice ok"); g }
        Err(e) => { println!("smithayprobe: GbmDevice FAILED: {}", chain(&e)); return; }
    };
    let display = match unsafe { EGLDisplay::new(gbm.clone()) } {
        Ok(d) => { println!("smithayprobe: EGLDisplay ok"); d }
        Err(e) => { println!("smithayprobe: EGLDisplay FAILED: {}", chain(&e)); return; }
    };
    match EGLDevice::device_for_display(&display) {
        Ok(d) => println!("smithayprobe: EGLDevice ok, render node {:?}, software {}", d.try_get_render_node(), d.is_software()),
        Err(e) => println!("smithayprobe: EGLDevice FAILED: {}", chain(&e)),
    }
    let ctx = match EGLContext::new_with_priority(&display, ContextPriority::High) {
        Ok(c) => { println!("smithayprobe: EGLContext ok, {} render / {} texture dmabuf formats", c.dmabuf_render_formats().iter().count(), c.dmabuf_texture_formats().iter().count()); c }
        Err(e) => { println!("smithayprobe: EGLContext FAILED: {}", chain(&e)); return; }
    };
    match unsafe { GlowRenderer::new(ctx) } {
        Ok(_) => println!("smithayprobe: GlowRenderer ok"),
        Err(e) => println!("smithayprobe: GlowRenderer FAILED: {}", chain(&e)),
    }
}
