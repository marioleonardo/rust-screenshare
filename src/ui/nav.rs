//! La barra in alto e quella delle sezioni.

use super::kit::{badge, colors, does, icon, person, state_color, u};
use super::*;
use video::look::Part;

fn drawing(t: Tab) -> &'static str {
    match t {
        Tab::Team => "users",
        Tab::Chat => "message-square",
        Tab::Calendar => "calendar-days",
        Tab::Cast => "monitor-up",
        Tab::Watch => "monitor-play",
        Tab::Settings => "settings",
    }
}

impl App {
    /// Le sezioni: di lato, o in basso se la finestra è stretta.
    pub(super) fn rail(&mut self, low: bool, cx: &mut Cx) -> Stateful<Div> {
        let (l, c) = (kit::look(cx), colors(cx));
        let names = l.shows(Part::Labels);
        let unread = self.unread();
        let mut bar = div().id("sezioni").flex().flex_none().items_center().gap_1().bg(c.side);
        bar = if low {
            bar.w_full().px_1().py_1()
        } else {
            bar.flex_col().w(u(if names { 90.0 } else { 56.0 })).pb_2().overflow_y_scroll()
        };
        for t in Tab::ALL.into_iter().filter(|t| t.shown(&l)) {
            if t == Tab::Settings && !low {
                bar = bar.child(div().flex_1());
            }
            let (on, n) = (t == self.tab, if t == Tab::Chat { unread } else { 0 });
            let ink = if on { c.accent } else { c.soft };
            let label = if n > 0 { format!("{} ({n})", t.label()) } else { t.label().into() };
            let mut b = div().id(t.label()).role(Role::Button).aria_label(label).aria_selected(on).test_support();
            b = b
                .relative()
                .flex()
                .flex_none()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(u(3.0))
                .rounded_lg()
                .cursor_pointer();
            b = b
                .h(u(if names { 54.0 } else { 44.0 }))
                .text_color(ink)
                .text_size(u(if low { 10.0 } else { 11.0 }))
                .focusable()
                .tab_stop(true);
            b = if low { b.flex_1().min_w_0() } else { b.w(u(if names { 84.0 } else { 44.0 })) };
            b = b
                .hover(move |s| s.bg(c.accent.opacity(0.1)))
                .focus_visible(move |s| s.border_2().border_color(c.accent));
            if on {
                b = b.bg(c.back).font_weight(FontWeight::SEMIBOLD);
            }
            b = b.child(icon(drawing(t), 20.0, ink));
            if names {
                b = b.child(div().max_w_full().truncate().child(t.label()));
            }
            if n > 0 {
                b = b.child(div().absolute().top(u(3.0)).right(u(8.0)).child(badge(n, cx)));
            }
            bar = bar.child(b.on_click(does(cx, move |a, w, cx| {
                (a.tab, a.editing) = (t, None);
                a.focus.focus(w, cx);
            })));
        }
        bar
    }

    /// Al centro la ricerca, a destra la propria faccia.
    pub(super) fn top_bar(&mut self, w: &Window, cx: &mut Cx) -> Div {
        let c = colors(cx);
        let wide = w.viewport_size().width > px(620.0);
        let mut bar = div().flex().flex_none().items_center().gap_3().h(u(48.0)).px_3().bg(c.side);
        if wide {
            let logo = div().flex().items_center().justify_center().size(u(22.0)).rounded_md().bg(c.accent);
            let logo = logo.child(icon("monitor-up", 14.0, c.on));
            let name = div().flex().items_center().gap_2().w(u(200.0)).font_weight(FontWeight::BOLD);
            bar = bar.child(name.child(logo).child("Rustrovo"));
        }
        let find = div().id("cerca").role(Role::Button).aria_label("Cerca o vai a…").test_support();
        let find = find.flex().items_center().gap_2().px_3().h(u(32.0)).w_full().max_w(u(460.0)).rounded_lg();
        let find = find.bg(c.back).border_1().border_color(c.line).text_color(c.soft).cursor_pointer();
        let find = find.hover(move |s| s.border_color(c.accent)).on_click(does(cx, |a, _, _| a.jump.open()));
        let keys = if cfg!(target_os = "macos") { "Cmd+K" } else { "Ctrl+K" };
        let find = find.child(icon("search", 15.0, c.soft)).child(div().flex_1().truncate().child("Cerca o vai a…"));
        let find = find.when(wide, |d| d.child(div().text_size(u(12.0)).child(keys)));
        bar = bar.child(div().flex_1().flex().justify_center().child(find));
        let state = self.with(|l| l.state()).unwrap_or_default();
        let mut mine = div().flex().justify_end().when(wide, |d| d.w(u(200.0)));
        let here = self.with(|l| self.squad.label(l)).filter(|t| !t.is_empty());
        if let Some(here) = here {
            let one = |l: &std::rc::Rc<Lobby>| {
                let (server, on) = (l.server.clone(), l.server == self.squad.prefs.site.server);
                kit::tick(self.squad.label(l), on, move |a, _, _| a.go_to(&server))
            };
            let all = self.squad.all().iter().map(one).collect();
            mine = mine.items_center().gap_2().child(kit::choose("Server", here, all, cx));
        }
        if let Some(me) = &state.me {
            let status = state.card(&me.tag).map_or(video::chat::Status::Free, |c| c.status);
            let dot = state_color(self.squad.online(), status);
            let tip = format!("{}: {}", me.name, status.label());
            let b = div().id("io").role(Role::Button).aria_label("Il tuo profilo").test_support().cursor_pointer();
            let b = b.tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx));
            let b = b.on_click(does(cx, |a, _, _| a.tab = Tab::Settings));
            mine = mine.child(b.child(person(&me.tag, &me.name, 32.0, Some(dot), cx)));
        }
        bar.child(mine)
    }
}
