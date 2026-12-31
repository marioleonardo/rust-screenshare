#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui_kit::{px, size, AppContext, Bounds, TaskExt};
use screenshare::{agent, diary, ui};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    diary::start(args.iter().any(|a| a == agent::FLAG));
    if args.iter().any(|a| a == agent::FLAG) {
        if let Err(e) = agent::run() {
            eprintln!("{e}");
        }
        return;
    }
    let list = |flag: &str| {
        let v = args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
        v.map(|v| v.split(',').filter(|r| !r.is_empty()).map(String::from).collect::<Vec<_>>())
    };
    let (watch, seen) = (list(agent::WATCH), list(agent::SEEN).unwrap_or_default());
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let area = Bounds::centered(None, size(px(1000.0), px(720.0)), cx);
        gpui_kit::open_window(ui::window("Rustrovo", area), cx, move |w, cx| {
            // Chiusa la finestra principale si chiude tutto.
            w.on_window_should_close(cx, |_, cx| {
                cx.quit();
                true
            });
            cx.new(|cx| {
                let mut app = ui::App::new(w, cx);
                if let Some(rooms) = watch {
                    app.watch_team(rooms, seen);
                }
                app
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
