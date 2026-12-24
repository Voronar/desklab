//! desklab's manager: the virtual machines in a window. A client of the service like the
//! `desklab` command; closing it leaves everything running.
mod app;
mod link;

use gpui_kit::component::{Theme, TitleBar};
use gpui_kit::*;

fn main() {
    let client = match desklab_api::client::Client::from_env() {
        Ok(c) => c,
        Err(p) => {
            eprintln!("desklab-manager: {}", p.message);
            std::process::exit(1);
        }
    };
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(900.), px(660.)), cx))),
            window_min_size: Some(size(px(640.), px(420.))),
            app_id: Some("desklab-manager".into()),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("desklab");
            Theme::sync_system_appearance(Some(window), cx);
            window.observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx)).detach();
            let (orders, updates) = link::connect(client);
            cx.new(|cx| app::Manager::new(orders, updates, cx))
        })
        .detach_and_log_err(cx);
    });
}
