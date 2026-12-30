//! Il disegno nuovo, con dati finti: `disegno chat|chiamata|impostazioni [scuro]`.
use gpui_kit::component::{button::{Button, ButtonVariants}, input::{Input, InputState}, switch::Switch, Icon, Sizable, Size as Sz, Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::*;

#[derive(Clone, Copy)]
struct C { back: Hsla, card: Hsla, side: Hsla, line: Hsla, text: Hsla, soft: Hsla, accent: Hsla, on: Hsla, danger: Hsla, tint: Hsla, ok: Hsla }

fn h(c: u32) -> Hsla { rgb(c).into() }

fn colors(dark: bool) -> C {
    if dark {
        C { back: h(0x1b1b1f), card: h(0x27272d), side: h(0x121215), line: h(0x303038), text: h(0xe8eaed), soft: h(0xa3aab5), accent: h(0xa6a9ff), on: h(0x101622), danger: h(0xc4392f), tint: h(0x2d2e4a), ok: h(0x4ec98a) }
    } else {
        C { back: h(0xffffff), card: h(0xf4f4f7), side: h(0xebebf0), line: h(0xe2e2e8), text: h(0x1b1f26), soft: h(0x565e6a), accent: h(0x4f52b2), on: h(0xffffff), danger: h(0xb3261e), tint: h(0xe6e7f8), ok: h(0x1a8a52) }
    }
}

fn icon(name: &str, side: f32, c: Hsla) -> Icon { Icon::empty().path(format!("icons/{name}.svg")).size(px(side)).text_color(c) }

fn face(name: &str, side: f32) -> Div {
    let all = [0x1f5fb0, 0x5b3fb4, 0x156f42, 0x9a4608, 0xa3255e, 0x0f6a78];
    let n: usize = name.bytes().fold(7, |a, b| a * 31 % 9973 + b as usize);
    let two: String = name.split(' ').filter_map(|w| w.chars().next()).take(2).collect();
    div().flex().flex_none().items_center().justify_center().size(px(side)).rounded_full().bg(h(all[n % 6]))
        .text_color(white()).text_size(px(side * 0.38)).font_weight(FontWeight::SEMIBOLD).child(two)
}

fn person(name: &str, side: f32, dot: Option<Hsla>, ring: Hsla) -> Div {
    div().relative().flex_none().child(face(name, side)).when_some(dot, |d, c| {
        d.child(div().absolute().bottom(px(-1.)).right(px(-1.)).size(px(side * 0.36)).rounded_full().bg(c).border_2().border_color(ring))
    })
}

struct App { page: String, c: C, write: Entity<InputState>, find: Entity<InputState> }

impl App {
    fn rail(&self) -> Div {
        let c = self.c;
        let mut d = div().flex().flex_col().flex_none().items_center().gap_1().w(px(68.)).py_2().bg(c.side);
        for (i, name, on, n) in [("bell", "Attività", false, 2), ("message-square", "Chat", self.page == "chat", 5), ("users", "Room", false, 0),
            ("calendar-days", "Agenda", false, 0), ("phone", "Chiamate", self.page == "chiamata", 0), ("folder", "File", false, 0)] {
            let ink = if on { c.accent } else { c.soft };
            d = d.child(div().relative().flex().flex_col().items_center().justify_center().gap_1().w(px(60.)).h(px(54.)).rounded_lg()
                .when(on, |d| d.bg(c.back).font_weight(FontWeight::SEMIBOLD)).text_color(ink).text_size(px(11.))
                .child(icon(i, 20., ink)).child(name)
                .when(n > 0, |d| d.child(div().absolute().top(px(3.)).right(px(8.)).min_w(px(16.)).h(px(16.)).px_1().rounded_full().bg(c.danger).text_color(white())
                    .text_size(px(10.)).flex().items_center().justify_center().child(n.to_string()))));
        }
        let on = self.page == "impostazioni";
        d.child(div().flex_1()).child(div().flex().items_center().justify_center().size(px(44.)).rounded_lg().when(on, |d| d.bg(c.back)).child(icon("settings", 20., if on { c.accent } else { c.soft })))
            .child(person("Mario B", 34., Some(c.ok), c.side))
    }

    fn top(&self) -> Div {
        let c = self.c;
        div().flex().items_center().flex_none().h(px(48.)).px_4().bg(c.side)
            .child(div().w(px(220.)).flex().items_center().gap_2().font_weight(FontWeight::BOLD).child(div().size(px(22.)).rounded_md().bg(c.accent).flex().items_center().justify_center().child(icon("monitor-up", 14., c.on))).child("Rustrovo"))
            .child(div().flex_1().flex().justify_center().child(div().w(px(460.)).child(Input::new(&self.find).small().prefix(icon("search", 15., c.soft)))))
            .child(div().w(px(220.)).flex().justify_end().items_center().gap_2().text_size(px(12.)).text_color(c.soft).child(div().size(px(8.)).rounded_full().bg(c.ok)).child("Azienda Esempio"))
    }

    fn list(&self) -> Div {
        let c = self.c;
        let mut d = div().flex().flex_col().flex_none().w(px(300.)).p_2().gap(px(2.)).bg(c.card).border_r_1().border_color(c.line)
            .child(div().flex().items_center().px_2().py_1().child(div().flex_1().text_size(px(18.)).font_weight(FontWeight::BOLD).child("Chat"))
                .child(Button::new("filtro").ghost().icon(icon("list-filter", 17., c.soft)).tooltip("Filtra")).child(Button::new("nuova").ghost().icon(icon("square-pen", 17., c.soft)).tooltip("Nuova chat")));
        let head = |t: &str| div().px_2().pt_3().pb_1().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.soft).child(t.to_string());
        d = d.child(head("Fissate"));
        for (i, (who, say, at, n, on, room)) in [("Progetto Web", "Anna: ho aggiornato la bozza", "10:42", 0, true, true), ("Bruno Neri", "Ci vediamo dopo 👍", "10:15", 2, false, false),
            ("", "", "", 0, false, false), ("Carla Viola", "Ti mando lo schermo?", "09:58", 0, false, false), ("Assistenza", "Dario: risolto, grazie", "ieri", 3, false, true),
            ("Dario Blu", "Tu: va bene, domani alle 15", "ieri", 0, false, false), ("Riunione del lunedì", "Appunti della riunione", "lun", 0, false, true)].into_iter().enumerate() {
            if who.is_empty() { d = d.child(head("Recenti")); continue }
            let dot = (!room).then_some(if i % 2 == 1 { c.ok } else { h(0xe0a030) });
            d = d.child(div().flex().items_center().gap_3().px_2().h(px(54.)).rounded_lg().when(on, |d| d.bg(c.tint))
                .child(if room { div().flex().flex_none().items_center().justify_center().size(px(36.)).rounded_lg().bg(c.accent.opacity(0.18)).child(icon("users", 18., c.accent)) } else { person(who, 36., dot, c.card) })
                .child(div().flex_1().min_w_0()
                    .child(div().flex().gap_2().child(div().flex_1().truncate().when(n > 0 || on, |d| d.font_weight(FontWeight::SEMIBOLD)).child(who)).child(div().text_size(px(11.)).text_color(c.soft).child(at)))
                    .child(div().flex().gap_2().items_center().child(div().flex_1().truncate().text_size(px(12.5)).text_color(c.soft).child(say))
                        .when(n > 0, |d| d.child(div().px(px(6.)).rounded_full().bg(c.accent).text_color(c.on).text_size(px(11.)).font_weight(FontWeight::BOLD).child(n.to_string()))))));
        }
        d
    }

    fn chat(&self) -> Div {
        let c = self.c;
        let msg = |who: &str, at: &str, text: &str, mine: bool, extra: Option<Div>| {
            div().flex().gap_3().when(mine, |d| d.justify_end()).when(!mine, |d| d.child(div().pt_1().child(face(who, 32.))))
                .child(div().flex().flex_col().gap_1().max_w(px(560.)).when(mine, |d| d.items_end())
                    .child(div().flex().gap_2().items_baseline().text_size(px(12.)).text_color(c.soft).when(!mine, |d| d.child(div().text_color(c.text).font_weight(FontWeight::SEMIBOLD).child(who.to_string()))).child(at.to_string()))
                    .child(div().px_3().py_2().rounded_xl().bg(if mine { c.tint } else { c.card }).child(text.to_string()).children(extra)))
        };
        let react = |e: &str, n: u32| div().flex().gap_1().items_center().px_2().py(px(1.)).rounded_full().border_1().border_color(c.line).bg(c.back).text_size(px(12.)).child(e.to_string()).child(n.to_string());
        let file = div().mt_2().flex().items_center().gap_3().p_2().rounded_lg().bg(c.back).border_1().border_color(c.line).child(icon("file-text", 22., c.accent))
            .child(div().child(div().font_weight(FontWeight::SEMIBOLD).child("bozza-v3.pdf")).child(div().text_size(px(12.)).text_color(c.soft).child("1,2 MB"))).child(div().flex_1()).child(icon("download", 17., c.soft));
        let tool = |id: &'static str, i: &str, t: &'static str| Button::new(id).ghost().icon(icon(i, 18., c.soft)).tooltip(t);
        div().flex_1().min_w_0().flex().flex_col().bg(c.back)
            .child(div().flex().items_center().gap_3().px_4().h(px(56.)).flex_none().border_b_1().border_color(c.line)
                .child(div().flex().items_center().justify_center().size(px(34.)).rounded_lg().bg(c.accent.opacity(0.18)).child(icon("users", 18., c.accent)))
                .child(div().flex_1().child(div().font_weight(FontWeight::BOLD).text_size(px(15.)).child("Progetto Web")).child(div().text_size(px(12.)).text_color(c.soft).child("6 persone · 4 disponibili")))
                .child(Button::new("entra").primary().icon(icon("video", 16., c.on)).label("Entra"))
                .child(tool("schermo", "monitor-up", "Condividi lo schermo")).child(tool("aggiungi", "user-round-plus", "Aggiungi persone")).child(tool("dettagli", "panel-right", "Dettagli")))
            .child(div().flex().gap_5().px_4().flex_none().border_b_1().border_color(c.line).text_color(c.soft)
                .child(div().py_2().border_b_2().border_color(c.accent).text_color(c.text).font_weight(FontWeight::SEMIBOLD).child("Conversazione")).child(div().py_2().child("File")).child(div().py_2().child("Attività")).child(div().py_2().child("Riunioni")))
            .child(div().flex_1().min_h_0().overflow_hidden().flex().flex_col().justify_end().gap_4().px_6().py_4()
                .child(div().flex().items_center().gap_3().text_size(px(12.)).text_color(c.soft).child(div().flex_1().h(px(1.)).bg(c.line)).child("Oggi").child(div().flex_1().h(px(1.)).bg(c.line)))
                .child(msg("Bruno Neri", "10:31", "Ho guardato lo schermo di ieri: la parte in alto va bene, quella in basso si legge male quando la finestra è piccola.", false, None))
                .child(div().child(msg("Anna Rossi", "10:38", "Sistemato! Ecco la bozza nuova, perché così è più chiara 🎉", false, Some(file)))
                    .child(div().flex().gap_1().pl(px(44.)).pt_1().child(react("👍", 3)).child(react("🚀", 1)).child(div().pl_2().text_size(px(12.)).text_color(c.accent).font_weight(FontWeight::SEMIBOLD).child("4 risposte · ultima alle 10:41"))))
                .child(msg("", "10:42 · Letto", "Perfetto, la guardo adesso. Ne parliamo in chiamata tra dieci minuti?", true, None))
                .child(div().flex().items_center().gap_3().p_3().rounded_xl().border_1().border_color(c.accent.opacity(0.4)).bg(c.accent.opacity(0.07))
                    .child(icon("monitor-up", 20., c.accent)).child(div().flex_1().child(div().font_weight(FontWeight::SEMIBOLD).child("Anna sta trasmettendo")).child(div().text_size(px(12.)).text_color(c.soft).child("Da 2 minuti · 3 persone guardano")))
                    .child(Button::new("piccola").ghost().label("In piccolo")).child(Button::new("guarda").primary().label("Guarda"))))
            .child(div().flex_none().px_4().pb_4().child(div().flex().flex_col().gap_1().p_2().rounded_xl().border_1().border_color(c.line).bg(c.card)
                .child(Input::new(&self.write).appearance(false))
                .child(div().flex().items_center().child(tool("allega", "paperclip", "Allega")).child(tool("emoji", "face-slightly-smiling", "Emoji")).child(tool("formato", "bold", "Formato")).child(tool("vocale", "mic", "Messaggio vocale")).child(tool("orario", "clock", "Invia più tardi"))
                    .child(div().flex_1()).child(Button::new("invia").primary().icon(icon("send", 16., c.on)).tooltip("Invia")))))
    }

    fn call(&self) -> Div {
        let c = self.c;
        let dark = h(0x15151a);
        let line = |w: f32, col: u32| div().h(px(9.)).w(relative(w)).rounded_sm().bg(h(col));
        let shared = div().flex_1().min_h_0().rounded_xl().overflow_hidden().relative().bg(h(0x0f1720)).child(div().size_full().flex().flex_col()
            .child(div().flex().items_center().gap_2().px_3().h(px(30.)).bg(h(0x1c2733)).child(div().size(px(10.)).rounded_full().bg(h(0xff5f57))).child(div().size(px(10.)).rounded_full().bg(h(0xfebc2e))).child(div().size(px(10.)).rounded_full().bg(h(0x28c840))))
            .child(div().flex_1().flex().child(div().w(px(150.)).p_3().flex().flex_col().gap_3().bg(h(0x141d27)).children([0.7, 0.5, 0.8, 0.6, 0.4, 0.7].map(|w| line(w, 0x33465a))))
                .child(div().flex_1().p_4().flex().flex_col().gap_3().children([(0.35, 0x7fb0ff), (0.6, 0x4b647d), (0.52, 0x6bd19a), (0.7, 0x4b647d), (0.3, 0xffb070), (0.64, 0x4b647d), (0.45, 0x7fb0ff), (0.58, 0x4b647d), (0.25, 0x6bd19a), (0.5, 0x4b647d)].map(|(w, k)| line(w, k))))))
            .child(div().absolute().left(px(12.)).bottom(px(12.)).flex().gap_2().items_center().px_3().py_1().rounded_full().bg(black().opacity(0.65)).text_color(white()).text_size(px(12.)).child(icon("monitor-up", 14., white())).child("Schermo di Anna Rossi · diretto, 8 ms"));
        let tile = |who: &'static str, talks: bool, mute: bool| div().relative().flex_1().h(px(118.)).rounded_xl().bg(h(0x26262e)).border_2().border_color(if talks { h(0x4ec98a) } else { h(0x26262e) }).flex().items_center().justify_center().child(face(who, 52.))
            .child(div().absolute().left(px(8.)).bottom(px(6.)).flex().gap_1().items_center().text_color(white()).text_size(px(12.)).child(icon(if mute { "mic-off" } else { "mic" }, 13., if mute { h(0xff8a80) } else { white() })).child(who));
        let big = |i: &str, t: &'static str, on: bool, red: bool| div().flex().flex_col().items_center().justify_center().gap_1().w(px(78.)).h(px(54.)).rounded_lg()
            .bg(if red { h(0xc4392f) } else if on { h(0x3a3b63) } else { h(0x24242b) }).text_color(white()).text_size(px(11.)).child(icon(i, 20., white())).child(t);
        div().flex_1().min_w_0().flex().flex_col().bg(dark).text_color(white())
            .child(div().flex().items_center().gap_3().px_4().h(px(48.)).flex_none().child(div().font_weight(FontWeight::BOLD).child("Progetto Web")).child(div().text_size(px(12.)).text_color(h(0xa3aab5)).child("12:04")).child(div().flex_1())
                .child(div().flex().gap_1().items_center().text_size(px(12.)).text_color(h(0xa3aab5)).child(icon("captions", 16., h(0xa3aab5))).child("Sottotitoli attivi")))
            .child(div().flex_1().min_h_0().flex().flex_col().gap_3().px_4().child(shared)
                .child(div().text_center().text_size(px(15.)).child("Anna: qui ho spostato il pulsante in alto, così si vede subito."))
                .child(div().flex().flex_none().gap_3().child(tile("Anna Rossi", true, false)).child(tile("Bruno Neri", false, true)).child(tile("Carla Viola", false, false)).child(tile("Mario B", false, true))))
            .child(div().flex_none().flex().justify_center().gap_2().py_3().child(big("mic-off", "Microfono", false, false)).child(big("video", "Webcam", true, false)).child(big("monitor-up", "Condividi", false, false)).child(big("hand", "Mano", false, false)).child(big("face-slightly-smiling", "Reazioni", false, false))
                .child(big("message-square", "Chat", false, false)).child(big("users", "Persone", false, false)).child(big("ellipsis", "Altro", false, false)).child(big("phone-off", "Esci", false, true)))
    }

    fn settings(&self) -> Div {
        let c = self.c;
        let mut nav = div().flex().flex_col().flex_none().w(px(240.)).p_2().gap(px(2.)).bg(c.card).border_r_1().border_color(c.line).child(div().px_2().py_2().text_size(px(18.)).font_weight(FontWeight::BOLD).child("Impostazioni"));
        for (i, t, on) in [("user-round", "Il tuo profilo", false), ("palette", "Aspetto", false), ("bell", "Notifiche", true), ("headphones", "Audio e video", false), ("monitor-up", "Trasmissione", false), ("laptop", "I miei dispositivi", false), ("server", "Server", false), ("shield", "Privacy e cifratura", false)] {
            nav = nav.child(div().flex().items_center().gap_3().px_3().h(px(38.)).rounded_lg().when(on, |d| d.bg(c.tint).font_weight(FontWeight::SEMIBOLD)).child(icon(i, 17., if on { c.accent } else { c.soft })).child(t));
        }
        let row = |t: &str, s: &str, end: AnyElement| div().flex().items_center().gap_4().px_4().py_3().border_t_1().border_color(c.line).mt(px(-1.)).child(div().flex_1().child(t.to_string()).child(div().text_size(px(12.5)).text_color(c.soft).child(s.to_string()))).child(end);
        let sw = |id: &'static str, on: bool| Switch::new(id).checked(on).into_any_element();
        let pick = |id: &'static str, t: &'static str| Button::new(id).outline().label(t).dropdown_caret(true).into_any_element();
        let card = || div().flex().flex_col().rounded_xl().border_1().border_color(c.line).bg(c.back).overflow_hidden();
        let head = |t: &str| div().pt_4().pb_2().font_weight(FontWeight::SEMIBOLD).child(t.to_string());
        div().flex_1().min_w_0().flex().child(nav).child(div().flex_1().min_w_0().px_8().py_5().bg(c.back).child(div().max_w(px(720.))
            .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child("Notifiche"))
            .child(head("Messaggi")).child(card().child(row("Avvisami dei messaggi nuovi", "Anche a finestra chiusa", sw("a", true))).child(row("Mostra il testo", "Nelle chat cifrate resta nascosto", sw("b", true))).child(row("Nelle room", "Quando avvisarti", pick("c", "Solo se mi nominano"))))
            .child(head("Quando qualcuno trasmette")).child(card().child(row("Come si apre", "Si può cambiare per ogni room", pick("d", "Finestra piccola"))).child(row("Audio", "Parte senza suono", sw("e", false))))
            .child(head("Non disturbare")).child(card().child(row("Orario libero", "Niente avvisi dalle 18:30 alle 8:30", sw("f", true))))))
    }
}

impl Render for App {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let c = self.c;
        let page = match self.page.as_str() { "chiamata" => div().flex_1().min_w_0().flex().child(self.call()), "impostazioni" => self.settings(), _ => div().flex_1().min_w_0().flex().child(self.list()).child(self.chat()) };
        div().size_full().flex().flex_col().bg(c.side).text_color(c.text).text_size(px(14.)).font_family("Inter").child(self.top())
            .child(div().flex_1().min_h_0().flex().child(self.rail()).child(div().flex_1().min_w_0().flex().rounded_tl_xl().overflow_hidden().border_l_1().border_t_1().border_color(c.line).child(page)))
    }
}

fn main() {
    let page = std::env::args().nth(1).unwrap_or("chat".into());
    let dark = std::env::args().nth(2).is_some();
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let c = colors(dark);
        Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
        Theme::update(cx, |t| {
        t.font_family = "Inter".into();
        t.primary = c.accent; t.primary_hover = c.accent.opacity(0.9); t.primary_active = c.accent.opacity(0.8); t.primary_foreground = c.on;
        t.button_primary = c.accent; t.button_primary_hover = c.accent.opacity(0.9); t.button_primary_active = c.accent.opacity(0.8); t.button_primary_foreground = c.on;
        t.background = c.back; t.foreground = c.text; t.border = c.line; t.input = c.line; t.muted_foreground = c.soft; t.radius = px(8.);
        });
        let o = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(1360.), px(850.))))), ..Default::default() };
        gpui_kit::open_window(o, cx, move |window, cx| {
            let write = cx.new(|cx| InputState::new(window, cx).placeholder("Scrivi a Progetto Web"));
            let find = cx.new(|cx| InputState::new(window, cx).placeholder("Cerca persone, messaggi e file"));
            cx.new(|_| App { page, c, write, find })
        }).detach_and_log_err(cx);
    });
}
#[allow(dead_code)]
fn _s(_: Sz) {}
