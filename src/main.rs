#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use screenshare::{agent, ui::App};

fn main() -> eframe::Result<()> {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == agent::FLAG) {
        if let Err(e) = agent::run() {
            eprintln!("{e}");
        }
        return Ok(());
    }
    let list = |flag: &str| {
        let v = args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
        v.map(|v| v.split(',').filter(|r| !r.is_empty()).map(String::from).collect::<Vec<_>>())
    };
    let (watch, seen) = (list(agent::WATCH), list(agent::SEEN).unwrap_or_default());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1000.0, 720.0]).with_min_inner_size([420.0, 480.0]),
        ..Default::default()
    };
    let start = |cc: &eframe::CreationContext<'_>| {
        let mut app = App::new(cc);
        if let Some(rooms) = watch {
            app.watch_team(rooms, seen);
        }
        Ok(Box::new(app) as Box<dyn eframe::App>)
    };
    eframe::run_native("Condivisione schermo", options, Box::new(start))
}
