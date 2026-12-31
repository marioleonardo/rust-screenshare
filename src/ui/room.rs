//! Le room: come si apre chi trasmette, chi bussa alla porta, codici e orari.

use super::kit::{alert, button, colors, danger, does, face, named, pill, pills, primary, row, strong, tool, u, weak};
use super::team::strip;
use super::*;
use crate::team::State;
use gpui_kit::component::{Disableable, Sizable};
use jiff::{tz::TimeZone, Timestamp, ToSpan, ZonedDateTime, ZonedDateTimeWith};
use std::rc::Rc;
use video::chat::{room_code, Door, Group};
use video::look::{How, Opening};
use video::team::{Ask, Share};

/// Uno schermo da annunciare, senza aprirlo.
pub(super) struct Offer {
    server: String,
    share: Share,
}

fn local(secs: u64) -> ZonedDateTime {
    ZonedDateTime::new(Timestamp::from_second(secs as i64).unwrap_or_default(), TimeZone::system())
}

fn secs(z: &ZonedDateTime) -> u64 {
    z.timestamp().as_second().max(0) as u64
}

fn when(d: &Door) -> String {
    if d.start == 0 {
        return "Quando vuoi".into();
    }
    let (a, b) = (local(d.start), local(d.end()));
    let day = |z: &ZonedDateTime| super::agenda::long(z.date());
    let hour = |z: &ZonedDateTime| format!("{:02}:{:02}", z.hour(), z.minute());
    let end = if a.date() == b.date() { hour(&b) } else { format!("{} {}", day(&b), hour(&b)) };
    format!("{}, {} – {end}", day(&a), hour(&a))
}

/// I campi in più di una room temporanea.
fn door(a: &mut App, f: impl FnOnce(&mut Door)) {
    if let Some(d) = a.talk.group.as_mut().and_then(|g| g.door.as_mut()) {
        f(d)
    }
}

impl App {
    /// Uno schermo nuovo: si apre come ha deciso chi guarda. Vero se deve venire davanti.
    pub(super) fn propose(&mut self, l: &Rc<Lobby>, x: &Share, o: Opening, focused: bool, w: &mut Window) -> bool {
        match o.how {
            How::Nothing => return false,
            How::Banner => {
                if !focused {
                    let text = format!("{} trasmette: {}", x.by.name, x.title);
                    crate::chat::notify(self.squad.label(l), text);
                }
                self.offers.push(Offer { server: l.server.clone(), share: x.clone() });
                return false;
            }
            How::Small => self.wall.small |= self.wall.is_empty(),
            How::Full => self.whole(w),
        }
        self.wall.open(self.waker.all(), l, x, o.sound);
        o.how == How::Full
    }

    /// Guarda uno schermo scelto con un clic: in grande, qui.
    pub(super) fn look_at(&mut self, l: &Rc<Lobby>, x: &Share, w: &mut Window, cx: &mut Cx) {
        let sound = self.squad.prefs.opening(x).sound;
        self.enlarge(w, cx);
        self.wall.open(self.waker.all(), l, x, sound);
    }

    /// Gli annunci ancora validi.
    pub(super) fn tidy_offers(&mut self) {
        let all = self.squad.all();
        self.offers.retain(|o| {
            let l = all.iter().find(|l| l.server == o.server);
            l.is_some_and(|l| l.state().share(o.share.id).is_some())
        });
    }

    pub(super) fn offer_bars(&mut self, cx: &mut Cx) -> Vec<Div> {
        let mut all = Vec::new();
        for o in &self.offers {
            let Some(l) = self.squad.all().iter().find(|l| l.server == o.server).cloned() else { continue };
            let room = o.share.group.as_ref().and_then(|g| l.state().title(g));
            let place = room.map(|r| format!(" in {r}")).unwrap_or_default();
            let (x, id) = (o.share.clone(), o.share.id);
            let look = primary("Guarda").on_click(does(cx, move |a, w, cx| {
                a.offers.retain(|o| o.share.id != id);
                a.look_at(&l, &x, w, cx);
            }));
            let no = button("Ignora").on_click(does(cx, move |a, _, _| a.offers.retain(|o| o.share.id != id)));
            let text = strong(format!("{} trasmette{place}: {}", o.share.by.name, o.share.title));
            all.push(
                strip(cx).child(kit::icon("monitor-play", 18.0, colors(cx).accent)).child(text).child(look).child(no),
            );
        }
        all
    }

    /// Gli ospiti che aspettano di entrare.
    pub(super) fn knock_bars(&mut self, cx: &mut Cx) -> Vec<Div> {
        let mut all = Vec::new();
        for l in self.squad.all() {
            let s = l.state();
            for k in &s.knocks {
                let room = s.title(&k.group).unwrap_or_default();
                let answer = |yes: bool| {
                    let (l, knock) = (l.clone(), k.id);
                    does(cx, move |_: &mut App, _, _| l.ask(Ask::Admit { knock, yes }))
                };
                let text = strong(format!("{} (ospite) vuole entrare in {room}", k.name));
                let yes = primary("Fai entrare").on_click(answer(true));
                let no = button("Rifiuta").on_click(answer(false));
                all.push(strip(cx).child(kit::icon("door-open", 18.0, colors(cx).ok)).child(text).child(yes).child(no));
            }
        }
        all
    }

    /// Chi sta trasmettendo o parlando in questa conversazione, con un pulsante per esserci.
    pub(super) fn room_bars(&mut self, s: &State, with: &str, cx: &mut Cx) -> Vec<Div> {
        let me = s.me.as_ref().map(|m| m.id);
        let mut all = Vec::new();
        for x in s.shares.iter().filter(|x| x.group.as_deref() == Some(with) && Some(x.by.id) != me) {
            let share = x.clone();
            let look = primary("Guarda").small().on_click(does(cx, move |a, w, cx| {
                if let Some(l) = a.squad.lobby.clone() {
                    a.look_at(&l, &share, w, cx);
                }
            }));
            let text = say(format!("{} sta trasmettendo: {}", x.by.name, x.title));
            all.push(strip(cx).child(text).child(look));
        }
        let here = |c: &&video::chat::Call| c.meeting.as_deref() == Some(with) && Some(c.id) != s.call;
        for c in s.calls.iter().filter(here).filter(|c| c.of.is_none() && !c.people.is_empty()) {
            let id = c.id;
            let enter = primary("Entra").small().on_click(does(cx, move |a, _, _| {
                if let Some(l) = a.squad.lobby.clone() {
                    a.squad.enter(&l, id);
                }
            }));
            let who: Vec<&str> = c.people.iter().map(|p| p.name.as_str()).collect();
            all.push(strip(cx).child(say(format!("In chiamata: {}", who.join(", ")))).child(enter));
        }
        all
    }

    /// Dal codice alla room.
    pub(super) fn code_form(&mut self, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let code = self.talk.code.clone()?;
        let shape = kit::Shape { hint: "abc-defg-hij".into(), focus: true, ..kit::Shape::default() };
        let field = self.field("codice-room", "Codice o link della room", &code, shape, w, cx, |a, t| {
            a.talk.code = Some(t);
        });
        let right = room_code(&code);
        let enter = primary("Entra").disabled(right.is_none()).on_click(does(cx, move |a, _, _| {
            if let Some(code) = right.clone() {
                a.talk.code = None;
                a.with(|l| l.ask(Ask::Room { code }));
            }
        }));
        Some(div().flex().gap_2().px_3().pt_2().child(div().flex_1().min_w_0().child(field)).child(enter))
    }

    /// Appena entrati in una room si apre, e si sceglie come vedere chi trasmette.
    pub(super) fn arrived(&mut self) {
        let Some(l) = self.squad.lobby.clone() else { return };
        if let Some(g) = l.take(|s| &mut s.entered) {
            self.talk.open(g, None);
            self.talk.room = true;
            self.tab = Tab::Chat;
        }
    }

    /// La pagina di una room.
    pub(super) fn room_page(&mut self, s: &State, g: &Group, cx: &mut Cx) -> Div {
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let mut page = kit::column().gap_4().w_full().max_w(u(560.0)).p_5();
        let back = tool("arrow-left", "Torna ai messaggi", false, cx).on_click(does(cx, |a, _, _| a.talk.room = false));
        page = page.child(row().child(back).child(kit::title(g.name.clone())));

        let own = self.squad.prefs.rooms.get(&g.id).copied();
        let now = own.unwrap_or_else(|| self.squad.prefs.usual());
        let set = |id: &str, o: Opening| {
            let id = id.to_string();
            move |a: &mut App| {
                a.squad.prefs.rooms.insert(id.clone(), o);
                a.squad.save();
            }
        };
        let id = g.id.clone();
        let how = pills(How::ALL, now.how, How::label, cx, move |a, how, _, _| {
            set(&id, Opening { how, ..now })(a);
        });
        let mut rule = kit::column().gap_2().child(how);
        if matches!(now.how, How::Small | How::Full) {
            let id = g.id.clone();
            rule = rule.child(kit::check("Con l'audio", now.sound, cx, move |a, sound, _, _| {
                set(&id, Opening { sound, ..now })(a);
            }));
        }
        rule = rule.child(if own.is_some() {
            let id = g.id.clone();
            let same = button("Come nelle altre room").small().on_click(does(cx, move |a, _, _| {
                a.squad.prefs.rooms.remove(&id);
                a.squad.save();
            }));
            row().child(same)
        } else {
            row().child(weak("È la regola generale, che si cambia nelle impostazioni.", cx))
        });
        // Con un'altra azienda lo schermo si mostra in chiamata.
        if s.office.partner(g).is_none() {
            page = page.child(named("Quando qualcuno trasmette qui", rule, cx));
        }

        if !g.members.is_empty() {
            let mut names: Vec<String> = g.members.iter().filter_map(|m| s.title(m)).collect();
            names.sort_by_key(|n| n.to_lowercase());
            page = page.child(named("Chi c'è", say(names.join(", ")), cx));
        }

        let Some(d) = &g.door else { return page };
        if d.closed {
            page = page.child(alert("È archiviata: nessuno può scriverci o entrare.", cx));
        }
        page = page.child(named("Quando", say(when(d)), cx));
        if g.hosts(me) && !d.closed {
            let url = d.url(&self.squad.prefs.site.server);
            let copy = |name: &'static str, t: String| {
                button(name)
                    .small()
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(t.clone())))
            };
            let code = div().text_size(u(20.0)).child(kit::copyable("codice", d.code.clone()));
            let line = row().child(code).child(copy("Copia link", url)).child(copy("Copia codice", d.code.clone()));
            let hint = match (d.ask, d.start) {
                (true, _) => "Chi non ha un account entra solo quando qualcuno lo accetta.",
                (_, 0) => "Chi non ha un account entra da solo se c'è già qualcuno; se no aspetta che lo accettiate.",
                _ => "Durante l'evento chi non ha un account entra da solo; fuori orario aspetta che lo accettiate.",
            };
            page = page.child(named("Per invitare", kit::column().gap_1().child(line).child(weak(hint, cx)), cx));
            page = page.children(self.guests(s, g, cx));
        }
        if g.by == me {
            let mut foot = row();
            let edit = g.clone();
            foot = foot
                .child(button("Modifica room").on_click(does(cx, move |a, _, _| a.talk.group = Some(edit.clone()))));
            let mut flip = g.clone();
            let d = flip.door.as_mut().unwrap();
            d.closed = !d.closed;
            let name = if d.closed { "Archivia" } else { "Riapri" };
            foot = foot.child(button(name).on_click(does(cx, move |a, _, _| {
                a.with(|l| l.ask(Ask::Group { group: flip.clone() }));
            })));
            page = page.child(foot);
        }
        page
    }

    /// Gli ospiti che sono dentro adesso.
    fn guests(&self, s: &State, g: &Group, cx: &mut Cx) -> Option<Div> {
        let call = s.calls.iter().filter(|c| c.meeting.as_ref() == Some(&g.id));
        let out = call.flat_map(|c| &c.people).filter(|p| !s.people.iter().any(|x| x.id == p.person));
        let all: Vec<_> = out
            .map(|p| {
                let person = p.person;
                let out = danger(format!("Fai uscire {}", p.name)).small();
                let out = out.on_click(does(cx, move |a, _, _| {
                    a.with(|l| l.ask(Ask::Oust { person }));
                }));
                row().child(face(&p.name, &p.name, 24.0)).child(say(p.name.clone())).child(out)
            })
            .collect();
        (!all.is_empty()).then(|| named("Ospiti dentro adesso", kit::column().gap_1().children(all), cx))
    }

    /// Fissa o temporanea, e se temporanea quando e per chi.
    pub(super) fn door_form(&mut self, s: &State, g: &Group, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let mut form = kit::column().gap_4();
        if g.id.is_empty() {
            if !s.office.rules.guests || s.level < 3 {
                return None;
            }
            let name = |t: bool| if t { "Temporanea" } else { "Fissa" };
            let kind = pills(&[false, true], g.door.is_some(), name, cx, |a, t, _, _| {
                if let Some(g) = &mut a.talk.group {
                    g.door = t.then(Door::default);
                }
            });
            let hint = "Quella temporanea ha un codice e un link, anche per chi non ha un account. Quella fissa è solo del team.";
            form = form.child(named("Che room è", kit::column().gap_1().child(kind).child(weak(hint, cx)), cx));
        }
        let Some(d) = g.door.clone() else { return Some(form) };
        let name = |e: bool| if e { "Per un evento" } else { "In qualsiasi momento" };
        let mut time = kit::column().gap_2().child(pills(&[false, true], d.start != 0, name, cx, |a, event, _, _| {
            door(a, |d| match event {
                true => (d.start, d.minutes) = (secs(&ZonedDateTime::now()).div_ceil(1800) * 1800, 60),
                false => (d.start, d.minutes, d.once) = (0, 0, false),
            });
        }));
        if d.start != 0 {
            let at = local(d.start);
            let step = |n: i64| {
                does(cx, move |a: &mut App, _, _| {
                    door(a, |d| d.start = local(d.start).checked_add(n.days()).map_or(d.start, |z| secs(&z)));
                })
            };
            let set = |a: &mut App, f: &dyn Fn(ZonedDateTimeWith) -> ZonedDateTimeWith| {
                door(a, |d| d.start = f(local(d.start).with()).build().map_or(d.start, |z| secs(&z)));
            };
            let before = tool("chevron-left", "Giorno prima", false, cx).on_click(step(-1));
            let after = tool("chevron-right", "Giorno dopo", false, cx).on_click(step(1));
            let hour = self.number("alle", "Ora", at.hour() as u32, 0..=23, w, cx, move |a, v| {
                set(a, &|z| z.hour(v as i8));
            });
            let minute = self.number("e", "Minuti", at.minute() as u32, 0..=59, w, cx, move |a, v| {
                set(a, &|z| z.minute(v as i8));
            });
            let long = self.number("per", "Durata", d.minutes, 5..=44_640, w, cx, |a, v| door(a, |d| d.minutes = v));
            let day = say(super::agenda::long(at.date()));
            let line = row().child(before).child(day).child(after).child(say("alle")).child(hour).child(say(":"));
            time = time.child(line.child(minute).child(say("per")).child(long).child(say("minuti")));
            time = time.child(kit::check("Archiviala quando l'evento è finito", d.once, cx, |a, on, _, _| {
                door(a, |d| d.once = on);
            }));
        }
        form = form.child(named("Quando", time, cx));
        let ask = kit::check("Accettate gli ospiti uno per uno", d.ask, cx, |a, on, _, _| door(a, |d| d.ask = on));
        let own = kit::check("Degli ospiti mi occupo solo io", d.own, cx, |a, on, _, _| door(a, |d| d.own = on));
        form = form.child(named("Chi non ha un account", kit::column().gap_1().child(ask).child(own), cx));
        if !g.id.is_empty() {
            let new = d.code.is_empty();
            form = form.child(kit::check("Cambia il codice: quello di prima smette di valere", new, cx, {
                let id = g.id.clone();
                move |a, on, _, _| {
                    let old = a.with(|l| l.state()).unwrap_or_default().office.groups;
                    let old = old.into_iter().find(|g| g.id == id).and_then(|g| g.door);
                    door(a, |d| d.code = old.filter(|_| !on).map(|d| d.code).unwrap_or_default());
                }
            }));
        }
        Some(form)
    }

    /// Le room in cui si può trasmettere.
    pub(super) fn room_pills(&self, s: &State, cx: &mut Cx) -> Vec<gpui_kit::component::button::Button> {
        let open = |g: &&Group| g.door.as_ref().is_none_or(|d| !d.closed);
        // Con un'altra azienda lo schermo si mostra in chiamata.
        let ours = |g: &&Group| s.office.partner(g).is_none();
        let all = s.office.groups.iter().filter(open).filter(ours).filter(|_| s.level >= 3);
        all.map(|g| {
            let (on, id) = (self.squad.room.as_ref() == Some(&g.id), g.id.clone());
            pill(g.name.clone(), on, cx, move |a, _, _| {
                a.squad.room = (!on).then(|| id.clone());
                a.squad.only.clear();
            })
        })
        .collect()
    }
}
