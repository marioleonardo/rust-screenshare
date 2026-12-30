use comune::{frames, message, scene, Meter, Scene, MESSAGES, TILE};
use gpui_kit::component::{input::{Input, InputState}, ActiveTheme};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Un video: tanti pezzi quanti ne servono, uno solo se si carica intero.
struct Video { w: usize, h: usize, parts: Vec<(usize, usize, usize, usize, Arc<RenderImage>)>, old: Vec<Arc<RenderImage>> }

fn cut(src: &[u8], w: usize, (x, y, pw, ph): (usize, usize, usize, usize)) -> Arc<RenderImage> {
    let data = if (pw * ph * 4) == src.len() { src.to_vec() } else {
        (y..y + ph).flat_map(|r| &src[(r * w + x) * 4..(r * w + x + pw) * 4]).copied().collect()
    };
    let img = image::RgbaImage::from_raw(pw as u32, ph as u32, data).unwrap();
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

struct App { scene: Scene, list: ListState, input: Entity<InputState>, src: Vec<Vec<u8>>, videos: Vec<Video>, k: usize, at: Option<Instant>, meter: Meter }

impl App {
    fn step(&mut self) {
        self.k += 1;
        let src = &self.src[self.k % self.src.len()];
        for v in &mut self.videos {
            for (i, p) in v.parts.iter_mut().enumerate() {
                // Nella scena a pezzi ne cambiano due, come quando si scrive.
                if self.scene == Scene::Tiles && (i + self.k) % 20 != 0 { continue }
                let new = cut(src, v.w, (p.0, p.1, p.2, p.3));
                v.old.push(std::mem::replace(&mut p.4, new));
            }
        }
        self.at = Some(Instant::now());
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Instant::now();
        let mut grid = div().flex().flex_wrap().size_full();
        for v in &mut self.videos {
            for o in v.old.drain(..) { let _ = window.drop_image(o); }
            let parts: Vec<_> = v.parts.iter().map(|p| (p.0, p.1, p.2, p.3, p.4.clone())).collect();
            let (w, h) = (v.w as f32, v.h as f32);
            let c = canvas(|_, _, _| (), move |b, _, window, _| {
                let k = (b.size.width / w).min(b.size.height / h);
                for (x, y, pw, ph, img) in parts {
                    let r = Bounds::new(b.origin + point(k * x as f32, k * y as f32), size(k * pw as f32, k * ph as f32));
                    let _ = window.paint_image(r, r, Corners::default(), img, 0, false);
                }
            }).size_full();
            grid = grid.child(if self.scene == Scene::Four { div().w(relative(0.5)).h(relative(0.5)) } else { div().size_full() }.child(c));
        }
        let muted = cx.theme().muted_foreground;
        let body = if self.videos.is_empty() {
            div().size_full().flex().flex_col()
                .child(list(self.list.clone(), move |i, _, _| {
                    let (who, text) = message(i);
                    div().px_4().py_1().child(div().text_sm().text_color(muted).child(who)).child(text).into_any_element()
                }).flex_1())
                .child(div().p_3().child(Input::new(&self.input)))
        } else { div().size_full().child(grid) };
        if self.scene == Scene::Scroll {
            self.list.scroll_by(px(37.));
            if self.list.logical_scroll_top().item_ix > MESSAGES - 60 { self.list.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) }) }
            window.request_animation_frame();
        }
        self.meter.frame(t.elapsed(), self.at.take().map(|a| a.elapsed()));
        div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground).child(body)
    }
}

fn main() {
    let start = Instant::now();
    let scene = scene();
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let o = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(720.)), cx))), inactive_frame_interval: None, ..Default::default() };
        gpui_kit::open_window(o, cx, move |window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Scrivi un messaggio"));
            cx.new(|cx: &mut Context<App>| {
                let (w, h) = scene.size();
                let src = if scene.videos() > 0 { frames(w, h) } else { vec![] };
                let t = if scene == Scene::Tiles { TILE } else { usize::MAX };
                let videos = (0..scene.videos()).map(|_| {
                    let mut parts = vec![];
                    for y in (0..h).step_by(t) { for x in (0..w).step_by(t) {
                        let (pw, ph) = (t.min(w - x), t.min(h - y));
                        parts.push((x, y, pw, ph, cut(&src[0], w, (x, y, pw, ph))));
                    } }
                    Video { w, h, parts, old: vec![] }
                }).collect();
                cx.spawn(async move |this, cx| {
                    let mut next = Instant::now();
                    loop {
                        next += Duration::from_micros(33_333);
                        cx.background_executor().timer(next.saturating_duration_since(Instant::now())).await;
                        let r = this.update(cx, |a: &mut App, cx| {
                            if scene.videos() > 0 { a.step(); cx.notify(); }
                            a.meter.tick("gpui");
                        });
                        if r.is_err() { break }
                    }
                }).detach();
                App { scene, list: ListState::new(MESSAGES, ListAlignment::Bottom, px(200.)), input, src, videos, k: 0, at: None, meter: Meter::new(start) }
            })
        }).detach_and_log_err(cx);
    });
}
