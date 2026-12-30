use comune::*;
use eframe::egui;
use std::time::{Duration, Instant};

struct App { scene: Scene, src: Vec<Vec<u8>>, tex: Vec<egui::TextureHandle>, k: usize, top: f32, next: Instant, text: String, meter: Meter }

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let t = Instant::now();
        let ctx = ui.ctx().clone();
        let mut late = None;
        if t >= self.next {
            self.next = (self.next + Duration::from_micros(33_333)).max(t);
            self.meter.tick("egui");
            if self.scene.videos() > 0 {
                let (w, h) = self.scene.size();
                self.k += 1;
                late = Some(Instant::now());
                for i in 0..self.scene.videos() {
                    let img = egui::ColorImage::from_rgba_premultiplied([w, h], &self.src[self.k % 4]);
                    match self.tex.get_mut(i) {
                        Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                        None => self.tex.push(ctx.load_texture("v", img, egui::TextureOptions::LINEAR)),
                    }
                }
            }
        }
        if self.tex.is_empty() {
            egui::Panel::bottom("campo").show(ui, |ui| { ui.add(egui::TextEdit::singleline(&mut self.text).hint_text("Scrivi un messaggio").desired_width(f32::INFINITY)); });
            let first = self.top as usize % (MESSAGES - 60);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for i in first..first + 24 {
                    let (who, text) = message(i);
                    ui.weak(who);
                    ui.label(text);
                }
            });
        } else {
            let area = ui.max_rect();
            for (i, t) in self.tex.iter().enumerate() {
                let r = if self.tex.len() == 1 { area } else {
                    let s = area.size() / 2.;
                    egui::Rect::from_min_size(area.min + egui::vec2((i % 2) as f32 * s.x, (i / 2) as f32 * s.y), s)
                };
                egui::Image::new((t.id(), r.size())).paint_at(ui, r);
            }
        }
        if self.scene == Scene::Scroll { self.top += 0.5; ctx.request_repaint(); }
        else if self.scene != Scene::Idle { ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now())); }
        self.meter.frame(t.elapsed(), late.map(|l| l.elapsed()));
    }
}

fn main() {
    let start = Instant::now();
    let scene = scene();
    let mut o = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([1280., 720.]), ..Default::default() };
    if cfg!(windows) {
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(s) = &mut o.wgpu_options.wgpu_setup { s.instance_descriptor.backends = eframe::wgpu::Backends::DX12; }
    }
    eframe::run_native("prova", o, Box::new(move |cc| {
        // Ferma, egui non disegna: la misura la sveglia ogni tanto.
        if scene == Scene::Idle {
            let c = cc.egui_ctx.clone();
            std::thread::spawn(move || for s in [4500, 10_500] { std::thread::sleep(Duration::from_millis(s)); c.request_repaint(); });
        }
        let (w, h) = scene.size();
        Ok(Box::new(App { scene, src: if scene.videos() > 0 { frames(w, h) } else { vec![] }, tex: vec![], k: 0, top: 9000., next: Instant::now(), text: String::new(), meter: Meter::new(start) }))
    })).unwrap();
}
