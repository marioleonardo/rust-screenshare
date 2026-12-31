//! I pezzi comuni: colori, testi, pulsanti, menu, campi, riquadri.

use super::*;
use gpui_kit::base::input::{InputEvent as Typed, InputState, TextareaState};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon as Svg, Selectable, Sizable, Theme, ThemeMode};
use std::collections::HashMap;
use std::rc::Rc;
use video::chat::Status;
use video::look::{self, Density, Look, Rgb};

pub type Cx<'a> = Context<'a, App>;
pub type Do = Rc<dyn Fn(&mut App, &mut Window, &mut Cx)>;
pub type Set = Rc<dyn Fn(&mut App, String)>;

/// Una misura che segue la grandezza scelta nelle impostazioni.
pub fn u(n: f32) -> Rems {
    rems(n / 16.0)
}

pub fn hue(c: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, c[0], c[1], c[2]])).into()
}

/// I colori di adesso.
#[derive(Clone, Copy)]
pub struct C {
    pub back: Hsla,
    pub card: Hsla,
    pub side: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub soft: Hsla,
    pub accent: Hsla,
    pub on: Hsla,
    pub danger: Hsla,
    pub ok: Hsla,
}

struct Skin(Look, C);
impl Global for Skin {}

pub fn look(cx: &Gpui) -> Look {
    cx.global::<Skin>().0.clone()
}

pub fn colors(cx: &Gpui) -> C {
    cx.global::<Skin>().1
}

/// Applica l'aspetto scelto a tutta l'app.
pub fn dress(l: &Look, w: &mut Window, cx: &mut Gpui) {
    let system = matches!(w.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    let dark = match l.theme {
        look::Theme::System => system,
        t => t == look::Theme::Dark,
    };
    let v = l.accent.colors(dark);
    // Chiaro: fogli bianchi su un fondo appena grigio. Scuro: il contrario.
    let c = C {
        back: hue(if dark { v.back } else { v.card }),
        card: hue(if dark { v.card } else { v.back }),
        side: hue(v.side),
        line: hue(v.line),
        text: hue(v.text),
        soft: hue(v.soft),
        accent: hue(v.accent),
        on: hue(v.on),
        danger: hue(v.danger),
        ok: hue(if dark { [0x4e, 0xc9, 0x8a] } else { [0x1a, 0x8a, 0x52] }),
    };
    cx.set_global(Skin(l.clone(), c));
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let size = px(16.0 * l.zoom.clamp(*Look::ZOOM.start(), *Look::ZOOM.end()) as f32 / 100.0);
    Theme::update(cx, |t| {
        (t.font_size, t.radius) = (size, px(8.0));
        (t.background, t.foreground, t.muted_foreground) = (c.back, c.text, c.soft);
        (t.border, t.input, t.ring, t.caret) = (c.line, c.line, c.accent, c.accent);
        (t.popover, t.popover_foreground) = (c.back, c.text);
        (t.accent, t.accent_foreground) = (c.accent.opacity(0.14), c.text);
        t.selection = c.accent.opacity(0.35);
        (t.link, t.link_hover, t.link_active) = (c.accent, c.accent, c.accent);
        (t.progress_bar, t.slider_bar) = (c.accent, c.accent);
        (t.primary, t.primary_foreground) = (c.accent, c.on);
        (t.primary_hover, t.primary_active) = (c.accent.opacity(0.9), c.accent.opacity(0.8));
        (t.button_primary, t.button_primary_foreground) = (c.accent, c.on);
        (t.button_primary_hover, t.button_primary_active) = (c.accent.opacity(0.9), c.accent.opacity(0.8));
        (t.danger, t.danger_foreground) = (c.danger, white());
        (t.button_danger, t.button_danger_foreground) = (c.danger, white());
        (t.button_danger_hover, t.button_danger_active) = (c.danger.opacity(0.9), c.danger.opacity(0.8));
    });
    w.refresh();
}

/// Quanto è alta una riga, secondo lo spazio scelto.
pub fn high(cx: &Gpui) -> f32 {
    match look(cx).density {
        Density::Compact => 40.0,
        Density::Normal => 52.0,
        Density::Airy => 62.0,
    }
}

/// Quello che succede a un clic.
pub fn does<F: Fn(&mut App, &mut Window, &mut Cx) + 'static>(
    cx: &Cx,
    f: F,
) -> impl Fn(&ClickEvent, &mut Window, &mut Gpui) + 'static + use<F> {
    let app = cx.weak_entity();
    move |_, w, cx| {
        let _ = app.update(cx, |a, cx| {
            f(a, w, cx);
            cx.notify();
        });
    }
}

/// Un clic che manda solo una richiesta al server.
pub fn asks(cx: &Cx, q: video::team::Ask) -> impl Fn(&ClickEvent, &mut Window, &mut Gpui) + 'static + use<> {
    does(cx, move |a, _, _| {
        a.with(|l| l.ask(q.clone()));
    })
}

pub fn run(f: impl Fn(&mut App, &mut Window, &mut Cx) + 'static) -> Do {
    Rc::new(f)
}

pub type Text = ObservedTextElement<Div>;

pub fn say(t: impl Into<SharedString>) -> Text {
    let t = t.into();
    div().min_w_0().child(t.clone()).test_text(t)
}

pub fn weak(t: impl Into<SharedString>, cx: &Gpui) -> Text {
    say(t).text_size(u(12.5)).text_color(colors(cx).soft)
}

pub fn strong(t: impl Into<SharedString>) -> Text {
    say(t).font_weight(FontWeight::SEMIBOLD)
}

pub fn title(t: impl Into<SharedString>) -> Text {
    say(t).text_size(u(20.0)).font_weight(FontWeight::BOLD)
}

pub fn alert(t: impl Into<SharedString>, cx: &Gpui) -> Text {
    let c = colors(cx);
    say(t).w_full().px_3().py_2().rounded_lg().bg(c.danger).text_color(white())
}

/// Una riga che va a capo.
pub fn row() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

pub fn column() -> Div {
    div().flex().flex_col().gap_3()
}

/// Un riquadro con dentro righe separate.
pub fn panel(cx: &Gpui) -> Div {
    let c = colors(cx);
    column().p_4().rounded_xl().border_1().border_color(c.line).bg(c.back)
}

pub fn line(cx: &Gpui) -> Div {
    div().h(px(1.0)).w_full().bg(colors(cx).line)
}

pub fn icon(name: &str, side: f32, c: Hsla) -> Svg {
    let path = format!("icons/{name}.svg");
    debug_assert!(matches!(gpui_kit::assets::AllAssets.load(&path), Ok(Some(_))), "manca il disegno {name}");
    Svg::empty().path(path).size(u(side)).text_color(c)
}

pub fn button(name: impl Into<SharedString>) -> Button {
    let name = name.into();
    Button::new(ElementId::Name(name.clone())).label(name).outline()
}

pub fn primary(name: impl Into<SharedString>) -> Button {
    let name = name.into();
    Button::new(ElementId::Name(name.clone())).label(name).primary()
}

pub fn danger(name: impl Into<SharedString>) -> Button {
    let name = name.into();
    Button::new(ElementId::Name(name.clone())).label(name).danger()
}

/// Un comando col solo disegno: il nome lo dicono il suggerimento e i lettori di schermo.
pub fn tool(drawing: &str, name: &'static str, on: bool, cx: &Gpui) -> Button {
    let c = colors(cx);
    let ink = if on { c.accent } else { c.soft };
    let b = Button::new(name).ghost().icon(icon(drawing, 18.0, ink)).tooltip(name).accessibility_label(name);
    b.selected(on)
}

/// Un comando di chiamata: disegno sopra, nome sotto.
pub fn big(
    drawing: &str,
    name: impl Into<SharedString>,
    on: bool,
    red: bool,
    cx: &Cx,
    f: impl Fn(&mut App, &mut Window, &mut Cx) + 'static,
) -> impl IntoElement {
    let c = colors(cx);
    let name = name.into();
    let ink = match (red, on) {
        (true, _) => white(),
        (_, true) => c.accent,
        _ => c.text,
    };
    let fill = match (red, on) {
        (true, _) => c.danger,
        (_, true) => c.accent.opacity(0.16),
        _ => c.card,
    };
    let b = div().id(ElementId::Name(name.clone())).role(Role::Button).aria_label(name.clone()).test_support();
    b.flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(u(3.0))
        .min_w(u(62.0))
        .px_1p5()
        .h(u(52.0))
        .rounded_lg()
        .cursor_pointer()
        .bg(fill)
        .hover(move |s| s.bg(if red { c.danger.opacity(0.85) } else { c.accent.opacity(0.2) }))
        .focusable()
        .tab_stop(true)
        .focus_visible(move |s| s.border_2().border_color(c.accent))
        .text_color(ink)
        .text_size(u(11.5))
        .whitespace_nowrap()
        .child(icon(drawing, 20.0, ink))
        .child(name)
        .on_click(does(cx, f))
}

/// Una casella da spuntare.
pub fn check(
    name: impl Into<SharedString>,
    on: bool,
    cx: &Cx,
    f: impl Fn(&mut App, bool, &mut Window, &mut Cx) + 'static,
) -> Checkbox {
    let name = name.into();
    let then = cx.listener(move |a, on: &bool, w, cx| {
        f(a, *on, w, cx);
        cx.notify();
    });
    Checkbox::new(ElementId::Name(name.clone())).label(name).checked(on).on_change(then)
}

/// Una scelta fra poche: pulsanti in fila, quello attivo è colorato.
pub fn pill(
    name: impl Into<SharedString>,
    on: bool,
    cx: &Cx,
    f: impl Fn(&mut App, &mut Window, &mut Cx) + 'static,
) -> Button {
    let name = name.into();
    pick(ElementId::Name(name.clone()), name, on, cx, f)
}

/// Come sopra, per scritte che cambiano o possono ripetersi.
pub fn pick(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    on: bool,
    cx: &Cx,
    f: impl Fn(&mut App, &mut Window, &mut Cx) + 'static,
) -> Button {
    let b = Button::new(id).label(name).small().aria_selected(on).on_click(does(cx, f));
    if on {
        b.primary()
    } else {
        b.outline()
    }
}

pub fn pills<T: Copy + PartialEq + 'static>(
    all: &[T],
    now: T,
    name: impl Fn(T) -> &'static str,
    cx: &Cx,
    f: impl Fn(&mut App, T, &mut Window, &mut Cx) + 'static,
) -> Div {
    let f = Rc::new(f);
    row().children(all.iter().map(|v| {
        let (f, v) = (f.clone(), *v);
        pill(name(v), v == now, cx, move |a, w, cx| f(a, v, w, cx))
    }))
}

/// Una voce di un menu.
#[derive(Clone)]
pub enum Item {
    Line,
    Go(SharedString, Do),
    Red(SharedString, Do),
    /// Nome, attiva, si può cambiare.
    Tick(SharedString, bool, bool, Do),
    More(SharedString, Vec<Item>),
}

pub fn go(name: impl Into<SharedString>, f: impl Fn(&mut App, &mut Window, &mut Cx) + 'static) -> Item {
    Item::Go(name.into(), run(f))
}

pub fn tick(name: impl Into<SharedString>, on: bool, f: impl Fn(&mut App, &mut Window, &mut Cx) + 'static) -> Item {
    Item::Tick(name.into(), on, true, run(f))
}

fn fill(
    mut m: PopupMenu,
    all: &[Item],
    app: &WeakEntity<App>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    for i in all {
        let item = |name: &SharedString, f: &Do| {
            let (app, f) = (app.clone(), f.clone());
            PopupMenuItem::new(name.clone()).on_click(move |_, w, cx| {
                let _ = app.update(cx, |a, cx| {
                    f(a, w, cx);
                    cx.notify();
                });
            })
        };
        m = match i {
            Item::Line => m.separator(),
            Item::Go(n, f) => m.item(item(n, f)),
            Item::Red(n, f) => m.item(item(n, f).danger()),
            Item::Tick(n, on, free, f) => m.item(item(n, f).checked(*on).disabled(!free)),
            Item::More(n, all) => {
                let (app, all) = (app.clone(), all.clone());
                m.submenu(n.clone(), w, cx, move |m, w, cx| fill(m, &all, &app, w, cx))
            }
        };
    }
    m
}

pub fn menu(b: Button, all: Vec<Item>, cx: &Cx) -> impl IntoElement {
    let app = cx.weak_entity();
    b.dropdown_menu(move |m, w, cx| {
        let m = m.scrollable(all.len() > 12).max_h(px(420.0));
        fill(m, &all, &app, w, cx)
    })
}

/// Una scelta fra tante: si vede quella di adesso.
pub fn choose(id: &'static str, now: impl Into<SharedString>, all: Vec<Item>, cx: &Cx) -> impl IntoElement {
    let now = now.into();
    let name = format!("{id}: {now}");
    menu(Button::new(id).label(now).outline().dropdown_caret(true).max_w(u(420.0)).accessibility_label(name), all, cx)
}

/// Un nome piccolo sopra a un comando.
pub fn named(name: impl Into<SharedString>, what: impl IntoElement, cx: &Gpui) -> Div {
    div().flex().flex_col().items_start().gap_1().child(weak(name, cx)).child(what)
}

pub fn progress(id: &'static str, part: f32) -> Progress {
    Progress::new(id).value(part.clamp(0.0, 1.0) * 100.0)
}

/// Le iniziali in un tondo.
pub fn face(tag: &str, name: &str, side: f32) -> Div {
    let d = div().flex().flex_none().items_center().justify_center().size(u(side)).rounded_full();
    let d = d.bg(hue(look::tint(tag))).text_color(white()).text_size(u(side * 0.38));
    d.font_weight(FontWeight::SEMIBOLD).child(look::initials(name))
}

/// Dove e come si trova una persona.
pub fn state_color(online: bool, s: Status) -> Hsla {
    hue(match (online, s) {
        (false, _) => [0x8a, 0x91, 0x9c],
        (_, Status::Free) => [0x2e, 0xa0, 0x5a],
        (_, Status::Away) => [0xd9, 0x9a, 0x1c],
        _ => [0xd0, 0x3a, 0x30],
    })
}

/// Le iniziali con il pallino dello stato.
pub fn person(tag: &str, name: &str, side: f32, dot: Option<Hsla>, cx: &Gpui) -> Div {
    let ring = colors(cx).back;
    div().relative().flex_none().child(face(tag, name, side)).when_some(dot, |d, c| {
        let p = div().absolute().bottom(px(-1.0)).right(px(-1.0)).size(u(side * 0.36));
        d.child(p.rounded_full().bg(c).border_2().border_color(ring))
    })
}

pub fn badge(n: usize, cx: &Gpui) -> Div {
    let d = div().flex().flex_none().items_center().justify_center().min_w(u(18.0)).h(u(18.0)).px(u(5.0));
    let text = if n > 99 { "99+".into() } else { n.to_string() };
    d.rounded_full()
        .bg(colors(cx).danger)
        .text_color(white())
        .text_size(u(11.0))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

/// Testo che si può copiare.
pub fn copyable(id: impl Into<ElementId>, t: impl Into<SharedString>) -> impl IntoElement {
    let t = t.into();
    div().min_w_0().child(gpui_kit::base::SelectableText::new(id, t.clone())).test_text(t)
}

enum Kind {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
    Slide(Entity<SliderState>),
}

struct Field {
    window: WindowId,
    kind: Kind,
    /// L'ultimo valore visto nell'app: se cambia lì, cambia anche nel campo.
    value: String,
    used: bool,
    /// Invio manda invece di andare a capo.
    sends: bool,
    _events: Subscription,
}

/// I campi di testo aperti. Quelli che non si disegnano più si buttano: il valore sta nell'app.
#[derive(Default)]
pub struct Fields(HashMap<String, Field>);

/// Com'è fatto un campo.
#[derive(Default, Clone)]
pub struct Shape {
    pub hint: SharedString,
    pub secret: bool,
    /// Quanti caratteri al massimo; 0 = quanti si vuole.
    pub most: usize,
    pub enter: Option<Do>,
    pub focus: bool,
}

pub fn hint(t: impl Into<SharedString>) -> Shape {
    Shape { hint: t.into(), ..Shape::default() }
}

impl Fields {
    /// Da chiamare alla fine di ogni disegno.
    pub fn tidy(&mut self, w: &Window) {
        let id = w.window_handle().window_id();
        self.0.retain(|_, f| f.window != id || std::mem::take(&mut f.used));
    }

    pub fn focused(&self, key: &str, w: &Window, cx: &Gpui) -> bool {
        self.0.get(key).is_some_and(|f| match &f.kind {
            Kind::Line(s) => s.focus_handle(cx).is_focused(w),
            Kind::Area(s) => s.focus_handle(cx).is_focused(w),
            Kind::Slide(_) => false,
        })
    }
}

impl App {
    /// Un campo di testo legato a un valore dell'app. `key` è unica finché il campo è sullo schermo.
    #[allow(clippy::too_many_arguments)]
    pub fn field(
        &mut self,
        key: &str,
        name: impl Into<SharedString>,
        value: &str,
        shape: Shape,
        w: &mut Window,
        cx: &mut Cx,
        set: impl Fn(&mut App, String) + 'static,
    ) -> Input {
        if !self.fields.0.contains_key(key) {
            let (focus, most) = (shape.focus, shape.most);
            let state = cx.new(|cx| {
                let s = InputState::new(w, cx).placeholder(shape.hint.clone()).masked(shape.secret);
                let s = s.default_value(value.to_string());
                if most > 0 {
                    s.validate(move |t, _| t.chars().count() <= most)
                } else {
                    s
                }
            });
            if focus {
                state.update(cx, |s, cx| s.focus(w, cx));
            }
            let enter = shape.enter;
            let events = cx.subscribe_in(&state, w, move |a, s, e: &Typed, w, cx| {
                match e {
                    Typed::Change => {
                        let v = s.read(cx).unmask_value().to_string();
                        set(a, v);
                    }
                    Typed::PressEnter { .. } => {
                        if let Some(f) = &enter {
                            f(a, w, cx);
                        }
                    }
                    _ => return,
                }
                cx.notify();
            });
            let f = Field {
                window: w.window_handle().window_id(),
                kind: Kind::Line(state),
                value: value.into(),
                used: true,
                sends: false,
                _events: events,
            };
            self.fields.0.insert(key.into(), f);
        }
        let f = self.fields.0.get_mut(key).unwrap();
        f.used = true;
        let Kind::Line(s) = &f.kind else { unreachable!() };
        if f.value != value {
            f.value = value.into();
            if s.read(cx).unmask_value() != value {
                s.update(cx, |s, cx| s.set_value(value.to_string(), w, cx));
            }
        }
        Input::new(s).aria_label(name)
    }

    /// Lo stesso, col suo nome sopra e largo quanto può.
    #[allow(clippy::too_many_arguments)]
    pub fn entry(
        &mut self,
        key: &str,
        name: &'static str,
        value: &str,
        shape: Shape,
        w: &mut Window,
        cx: &mut Cx,
        set: impl Fn(&mut App, String) + 'static,
    ) -> Div {
        let f = self.field(key, name, value, shape, w, cx, set);
        named(name, f, cx).w_full()
    }

    /// Un numero scritto a mano, tenuto nei limiti.
    #[allow(clippy::too_many_arguments)]
    pub fn number(
        &mut self,
        key: &str,
        name: &'static str,
        value: u32,
        range: std::ops::RangeInclusive<u32>,
        w: &mut Window,
        cx: &mut Cx,
        set: impl Fn(&mut App, u32) + 'static,
    ) -> Div {
        let shape = Shape { most: range.end().to_string().len(), ..Shape::default() };
        let f = self.field(key, name, &value.to_string(), shape, w, cx, move |a, t| {
            if let Ok(n) = t.trim().parse::<u32>() {
                set(a, n.clamp(*range.start(), *range.end()));
            }
        });
        div().w(u(72.0)).child(f)
    }

    /// Un testo su più righe. `enter`: cosa fa Invio; con Maiusc va a capo.
    #[allow(clippy::too_many_arguments)]
    pub fn area(
        &mut self,
        key: &str,
        name: impl Into<SharedString>,
        value: &str,
        rows: (usize, usize),
        shape: Shape,
        w: &mut Window,
        cx: &mut Cx,
        set: impl Fn(&mut App, String) + 'static,
    ) -> Textarea {
        if !self.fields.0.contains_key(key) {
            let state = cx.new(|cx| {
                let s = TextareaState::new(w, cx).auto_grow(rows.0, rows.1).placeholder(shape.hint.clone());
                s.default_value(value.to_string())
            });
            if shape.focus {
                state.update(cx, |s, cx| s.focus(w, cx));
            }
            let (enter, most) = (shape.enter.clone(), shape.most);
            let events = cx.subscribe_in(&state, w, move |a, s, e: &Typed, w, cx| {
                match e {
                    Typed::Change => {
                        let v = s.read(cx).value().to_string();
                        if most > 0 && v.chars().count() > most {
                            let cut: String = v.chars().take(most).collect();
                            s.update(cx, |s, cx| s.set_value(cut.clone(), w, cx));
                            set(a, cut);
                        } else {
                            set(a, v);
                        }
                    }
                    Typed::PressEnter { secondary, shift } => {
                        let submits = look(cx).enter && !shift || *secondary;
                        if let Some(f) = enter.as_ref().filter(|_| submits) {
                            f(a, w, cx);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            });
            let f = Field {
                window: w.window_handle().window_id(),
                kind: Kind::Area(state),
                value: value.into(),
                used: true,
                sends: false,
                _events: events,
            };
            self.fields.0.insert(key.into(), f);
        }
        let sends = shape.enter.is_some() && look(cx).enter;
        let f = self.fields.0.get_mut(key).unwrap();
        f.used = true;
        let Kind::Area(s) = &f.kind else { unreachable!() };
        s.update(cx, |s, cx| {
            if f.value != value && s.value() != value {
                s.set_value(value.to_string(), w, cx);
                let end = s.value().len();
                s.set_selected_range(end..end, cx);
            }
            if f.sends != sends {
                s.set_submit_on_enter(sends, cx);
            }
        });
        (f.value, f.sends) = (value.into(), sends);
        Textarea::new(s).aria_label(name)
    }

    /// Un cursore con il suo valore accanto.
    #[allow(clippy::too_many_arguments)]
    pub fn slide(
        &mut self,
        key: &str,
        name: &'static str,
        value: f32,
        (min, max, step): (f32, f32, f32),
        unit: &str,
        w: &mut Window,
        cx: &mut Cx,
        set: impl Fn(&mut App, f32, &mut Cx) + 'static,
    ) -> Div {
        if !self.fields.0.contains_key(key) {
            let state = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(value));
            let events = cx.subscribe(&state, move |a, _, e: &SliderEvent, cx| {
                if let SliderEvent::Change(v) = e {
                    set(a, v.end(), cx);
                    cx.notify();
                }
            });
            let f = Field {
                window: w.window_handle().window_id(),
                kind: Kind::Slide(state),
                value: value.to_string(),
                used: true,
                sends: false,
                _events: events,
            };
            self.fields.0.insert(key.into(), f);
        }
        let f = self.fields.0.get_mut(key).unwrap();
        f.used = true;
        let Kind::Slide(s) = &f.kind else { unreachable!() };
        if f.value != value.to_string() {
            f.value = value.to_string();
            if s.read(cx).value().end() != value {
                s.update(cx, |s, cx| s.set_value(value, w, cx));
            }
        }
        let bar = Slider::new(s).horizontal().accessibility_label(name);
        let line = div().flex().items_center().gap_3().w_full().max_w(u(360.0));
        named(name, line.child(div().flex_1().child(bar)).child(weak(format!("{value}{unit}"), cx)), cx).w_full()
    }

    /// Un pulsante che apre un riquadro con dentro quello che si vuole.
    #[allow(clippy::too_many_arguments)]
    pub fn pop<E: IntoElement>(
        &mut self,
        id: &str,
        b: impl IntoElement,
        wide: f32,
        w: &mut Window,
        cx: &mut Cx,
        inside: impl FnOnce(&mut App, &mut Window, &mut Cx) -> E,
    ) -> Div {
        let d = div().flex_none().child(b);
        if self.open.as_ref() != Some(&(w.window_handle().window_id(), id.to_string())) {
            return d;
        }
        let c = colors(cx);
        let inside = inside(self, w, cx);
        let close = cx.listener(|a, _: &MouseDownEvent, _, cx| {
            a.open = None;
            cx.notify();
        });
        let size = w.viewport_size();
        let back = div().w(size.width).h(size.height).occlude().on_mouse_down(MouseButton::Left, close);
        let area = div().id(SharedString::from(format!("riquadro-{id}"))).occlude().w(u(wide)).max_h(size.height * 0.8);
        let area = area.overflow_y_scroll().p_3().rounded_xl().bg(c.back).border_1().border_color(c.line).shadow_lg();
        let area = area.on_key_down(cx.listener(|a, e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" {
                a.open = None;
                cx.notify();
            }
        }));
        d.child(deferred(anchored().position(point(px(0.0), px(0.0))).child(back)).with_priority(1))
            .child(deferred(anchored().snap_to_window_with_margin(px(8.0)).child(area.child(inside))).with_priority(2))
    }

    /// Apre o chiude un riquadro.
    pub fn toggle(&mut self, id: &str, w: &Window) {
        let id = (w.window_handle().window_id(), id.to_string());
        self.open = if self.open.as_ref() == Some(&id) { None } else { Some(id) };
    }
}

/// Una finestrella al centro, sopra a tutto.
pub fn modal(
    wide: f32,
    top: bool,
    w: &Window,
    cx: &Cx,
    close: impl Fn(&mut App) + 'static,
    what: impl IntoElement,
) -> impl IntoElement {
    let c = colors(cx);
    let size = w.viewport_size();
    let close = Rc::new(close);
    let shut = close.clone();
    let back = div().w(size.width).h(size.height).occlude().bg(black().opacity(0.45)).flex().justify_center();
    let back = if top { back.items_start().pt(u(60.0)) } else { back.items_center() };
    let back = back.id("sfondo").on_click(cx.listener(move |a, _, _, cx| {
        close(a);
        cx.notify();
    }));
    let card = div().id("finestrella").occlude().w(u(wide)).max_w(size.width * 0.94).max_h(size.height * 0.85).p_4();
    let card = card.flex().flex_col().gap_3().rounded_xl().bg(c.back).border_1().border_color(c.line).shadow_lg();
    let card =
        card.on_click(|_, _, cx| cx.stop_propagation()).on_key_down(cx.listener(move |a, e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" {
                shut(a);
                cx.notify();
            }
        }));
    deferred(anchored().position(point(px(0.0), px(0.0))).child(back.child(card.child(what)))).with_priority(1)
}
