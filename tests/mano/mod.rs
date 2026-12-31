//! Una mano che usa l'app come una persona, senza aprire finestre.
//! Con SHOTS=<cartella> salva anche le schermate (serve Vulkan, anche software).
#![allow(dead_code)]

use gpui_kit::base::test_support::texts;
use gpui_kit::platform::current_headless_renderer;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use screenshare::ui;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Hand {
    cx: HeadlessAppContext,
    win: AnyWindowHandle,
    main: AnyWindowHandle,
    pub app: Entity<ui::App>,
}

fn shots() -> Option<std::path::PathBuf> {
    std::env::var_os("SHOTS").map(Into::into)
}

/// Sul Mac il resto della piattaforma vuole il thread principale, che le prove non hanno.
fn fonts() -> Arc<dyn PlatformTextSystem> {
    #[cfg(target_os = "macos")]
    return Arc::new(gpui_platform_apple::AppleTextSystem::new());
    #[cfg(not(target_os = "macos"))]
    gpui_kit::platform::current_platform(true).text_system()
}

impl Hand {
    pub fn new(wide: f32, high: f32) -> Hand {
        let draw = || if shots().is_some() { current_headless_renderer() } else { Ok(None) };
        let mut cx = HeadlessAppContext::with_platform(fonts(), Arc::new(gpui_kit::assets::AllAssets), draw);
        cx.allow_parking();
        cx.update(gpui_kit::init);
        let mut app = None;
        let win = cx.open_window(size(px(wide), px(high)), |w, cx| {
            let a = cx.new(|cx| ui::App::new(w, cx));
            app = Some(a.clone());
            cx.new(|cx| base::Root::new(a, w, cx))
        });
        let win = win.unwrap().into();
        let mut h = Hand { win, main: win, app: app.unwrap(), cx };
        h.with(|w, _| w.activate_window());
        h.step();
        h
    }

    pub fn with<T>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        self.cx.update_window(self.win, |_, w, cx| f(w, cx)).unwrap()
    }

    /// Passa all'altra finestra aperta: la finestrella degli schermi, o di nuovo quella principale.
    #[track_caller]
    pub fn other(&mut self) {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            self.step();
            let now = self.win;
            let all = self.cx.update(|cx| cx.windows());
            if let Some(w) = all.into_iter().find(|w| *w != now) {
                self.win = w;
                return self.step();
            }
            assert!(Instant::now() < end, "c'è una finestra sola");
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    pub fn app_mut(&mut self, f: impl FnOnce(&mut ui::App)) {
        let app = self.app.clone();
        self.with(|_, cx| app.update(cx, |a, _| f(a)));
        self.step();
    }

    /// Torna alla finestra principale, anche se quella in cui si era non c'è più.
    pub fn back(&mut self) {
        self.win = self.main;
        self.step();
    }

    /// Un attimo di vita dell'app.
    pub fn step(&mut self) {
        self.cx.advance_clock(Duration::from_millis(20));
        self.cx.run_until_parked();
        // La finestrella può essersi chiusa: si torna in quella principale.
        if self.cx.update_window(self.win, |_, w, cx| w.render_frame(cx)).is_err() {
            self.win = self.main;
            self.with(|w, cx| w.render_frame(cx));
        }
    }

    /// Tutto quello che c'è scritto, anche fuori dalla vista.
    pub fn all(&mut self) -> Vec<String> {
        self.with(|w, _| {
            let mut all: Vec<String> = texts(w).iter().map(|t| t.text().to_string()).collect();
            for e in w.elements() {
                all.extend([e.label(), e.value(), e.placeholder()].into_iter().flatten().map(String::from));
            }
            all
        })
    }

    pub fn has(&mut self, text: &str) -> bool {
        self.all().iter().any(|t| t.contains(text))
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, f: impl Fn(&mut Hand) -> bool) {
        // I computer della CI possono essere molto lenti.
        let end = Instant::now() + Duration::from_secs(40);
        while Instant::now() < end {
            self.step();
            if f(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        self.shot("errore");
        panic!("mai visto: {what}. C'era: {}", self.all().join(" | "));
    }

    #[track_caller]
    pub fn sees(&mut self, text: &str) {
        self.until(text, |h| h.has(text));
    }

    /// Finché non sparisce.
    #[track_caller]
    pub fn gone(&mut self, text: &str) {
        self.until(&format!("«{text}» che sparisce"), |h| !h.has(text));
    }

    pub fn find(&mut self, name: &str) -> Option<ElementSnapshot> {
        self.with(|w, _| {
            let all = w.find_all_by_label(name);
            all.iter().find(|e| e.visible()).or(all.first()).cloned()
        })
    }

    #[track_caller]
    pub fn click(&mut self, name: &str) {
        self.until(name, |h| h.find(name).is_some());
        self.show(name);
        let e = self.find(name).unwrap();
        assert_ne!(e.disabled(), Some(true), "spento: {name}");
        self.click_at(e.bounds().center());
    }

    /// Per i pulsanti la cui scritta cambia di continuo.
    #[track_caller]
    pub fn click_like(&mut self, start: &str) {
        self.sees(start);
        let name = self.all().into_iter().find(|t| t.starts_with(start)).unwrap();
        let p = self.find(&name).unwrap().bounds().center();
        self.click_at(p);
    }

    /// Porta il mouse su un testo.
    #[track_caller]
    pub fn over(&mut self, text: &str) {
        self.sees(text);
        let found =
            self.with(|w, _| texts(w).iter().rev().find(|t| t.visible() && t.text() == text).map(|t| t.bounds()));
        let p = found.unwrap_or_else(|| panic!("non si vede: {text}")).center();
        self.with(|w, cx| w.pointer_move(p, None, cx));
        self.step();
    }

    /// Sceglie una voce di menu, che può non avere un nome per i lettori di schermo.
    #[track_caller]
    pub fn menu(&mut self, name: &str) {
        self.click(name);
    }

    pub fn click_at(&mut self, p: Point<Pixels>) {
        self.with(|w, cx| {
            w.pointer_move(p, None, cx);
            w.pointer_down(p, MouseButton::Left, cx);
            w.pointer_up(p, MouseButton::Left, cx);
        });
        self.step();
    }

    /// Scorre finché si vede tutto.
    #[track_caller]
    pub fn show(&mut self, name: &str) {
        for i in 0..60 {
            let e = self.find(name).unwrap_or_else(|| panic!("non c'è più: {name}"));
            let size = self.with(|w, _| w.viewport_size());
            let b = e.bounds();
            if e.visible() && b.top() >= px(0.0) && b.bottom() <= size.height {
                return;
            }
            let up = if i < 30 { b.center().y < size.height / 2.0 } else { i < 45 };
            let delta = ScrollDelta::Pixels(point(px(0.0), px(if up { 120.0 } else { -120.0 })));
            let position = point(size.width * 0.6, size.height * if i % 2 == 0 { 0.6 } else { 0.85 });
            self.with(|w, cx| {
                w.dispatch_event(ScrollEvent { position, delta, ..Default::default() }.to_platform_input(), cx);
            });
            self.step();
        }
        self.shot("errore");
        panic!("non si riesce a vedere: {name}");
    }

    /// Scrive in un campo, scelto per nome.
    #[track_caller]
    pub fn write(&mut self, field: &str, text: &str) {
        self.click(field);
        self.input(text);
    }

    pub fn input(&mut self, text: &str) {
        self.with(|w, cx| w.input(text, cx));
        self.step();
    }

    pub fn press(&mut self, key: &str) {
        self.with(|w, cx| w.press(key, cx));
        self.step();
    }

    pub fn drag(&mut self, from: [f32; 2], to: [f32; 2]) {
        let at = |i: f32| point(px(from[0] + (to[0] - from[0]) * i / 8.0), px(from[1] + (to[1] - from[1]) * i / 8.0));
        self.with(|w, cx| w.pointer_move(at(0.0), None, cx));
        self.with(|w, cx| w.pointer_down(at(0.0), MouseButton::Left, cx));
        for i in 1..=8 {
            self.with(|w, cx| w.pointer_move(at(i as f32), Some(MouseButton::Left), cx));
            self.step();
        }
        self.with(|w, cx| w.pointer_up(at(8.0), MouseButton::Left, cx));
        self.step();
    }

    pub fn copied(&mut self) -> String {
        self.with(|_, cx| cx.read_from_clipboard()).and_then(|c| c.text()).unwrap_or_default()
    }

    pub fn resize(&mut self, wide: f32, high: f32) {
        self.with(|w, cx| {
            w.resize(size(px(wide), px(high)));
            w.bounds_changed(cx);
        });
        self.step();
        self.step();
    }

    pub fn shot(&mut self, name: &str) {
        if let Some(dir) = shots() {
            self.step();
            let image = self.cx.capture_screenshot(self.win).unwrap();
            image.save(dir.join(format!("app-{name}.png"))).unwrap();
        }
    }
}
