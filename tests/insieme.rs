//! In chiamata: faccine, sottotitoli, tasti veloci. E un orario che va bene a tutti.

mod mano;
mod squadra;

use mano::Hand;
use squadra::{hear, say, team, Team};
use std::time::Duration;
use video::team::*;

#[test]
fn in_chiamata_insieme() {
    let Team { rt, mut bruno, dir, .. } = team();
    let mut h = Hand::new(1100.0, 760.0);
    h.sees("Bruno Prova");
    let tag = rt.block_on(async {
        say(&mut bruno, Ask::Inbox { keeps: true }).await;
        hear(&mut bruno, |t| match t {
            Tell::Contacts { contacts } => contacts.into_iter().find(|c| c.name == "Bruno Prova").map(|c| c.tag),
            _ => None,
        })
        .await
    });

    // Domani, o il primo giorno di lavoro, Bruno è occupato tutta la mattina.
    h.click("Calendario");
    h.click("Nuova riunione");
    h.write("Titolo", "Punto con Bruno");
    h.click("Bruno Prova");
    h.click("Trova un orario libero per tutti");
    h.sees("Liberi tutti");
    let all = |h: &mut Hand| h.all().into_iter().filter(|t| t.contains(" alle ") && t.len() < 20).collect::<Vec<_>>();
    let first = all(&mut h);
    assert_eq!(first.len(), 6, "{first:?}");
    let morning = first.iter().rfind(|t| t.ends_with("09:00")).unwrap().clone();
    h.click(&morning);
    h.shot("orari");
    h.click("Crea riunione");
    h.sees("Riunione salvata.");
    let start = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Meetings { meetings } => meetings.first().map(|m| (m.start, m.invited.clone())),
        _ => None,
    }));
    assert_eq!(start.1, [tag]);
    h.click("Nuova riunione");
    h.write("Titolo", "Un'altra");
    h.click("Bruno Prova");
    h.click("Trova un orario libero per tutti");
    h.sees("Liberi tutti");
    let day = morning.trim_end_matches("09:00");
    let now = all(&mut h);
    assert!(!now.contains(&morning) && now.contains(&format!("{day}09:30")), "{now:?}");
    h.click("Lascia stare");

    h.click("Chat");
    h.click("Bruno Prova");
    h.click("Chiama");
    h.sees("Anna Prova e Bruno Prova");
    let call = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Calls { calls } => calls.first().map(|c| c.id),
        _ => None,
    }));
    rt.block_on(say(&mut bruno, Ask::Join { share: call }));
    h.sees("Bruno Prova (muto)");
    h.click("Reagisci");
    h.shot("reagisci");
    h.click("👏");
    let got = rt.block_on(hear(&mut bruno, |t| if let Tell::Cheered { emoji, .. } = t { Some(emoji) } else { None }));
    assert_eq!(got, "👏");
    h.sees("Tu 👏");
    rt.block_on(say(&mut bruno, Ask::Cheer { share: call, emoji: "🎉".into() }));
    h.sees("🎉 Bruno Prova (muto)");
    h.shot("faccine");
    h.gone("🎉 Bruno Prova (muto)");

    // Bruno scrive i sottotitoli: qui basta accenderli.
    h.click("Sottotitoli");
    h.sees("li può accendere chiunque");
    h.shot("sottotitoli-modello");
    h.press("escape");
    rt.block_on(say(&mut bruno, Ask::Captions { share: call, on: true }));
    std::thread::sleep(Duration::from_millis(500));
    h.click("Sottotitoli");
    h.sees("I sottotitoli li scrive il computer di Bruno Prova.");
    let text = "Buongiorno, cominciamo dal preventivo di gennaio".to_string();
    rt.block_on(say(&mut bruno, Ask::Caption { share: call, who: 0, text }));
    h.sees("Bruno Prova: Buongiorno, cominciamo dal preventivo di gennaio");
    h.shot("sottotitoli");
    h.click("Sottotitoli");
    h.gone("Bruno Prova: Buongiorno");

    // Gli stessi tasti di Google Meet.
    let main = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    let hand = |up: bool| {
        move |t| match t {
            Tell::Calls { calls } => calls.first()?.people.iter().any(|p| p.hand).eq(&up).then_some(()),
            _ => None,
        }
    };
    h.press(&format!("{main}-alt-h"));
    h.sees("Abbassa la mano");
    rt.block_on(hear(&mut bruno, hand(true)));
    h.press(&format!("{main}-alt-h"));
    rt.block_on(hear(&mut bruno, hand(false)));
    h.press("alt-1");
    h.sees("Nessuno sta trasmettendo.");
    h.press(&format!("{main}-/"));
    h.sees("Cambia sezione");
    h.shot("scorciatoie");
    let _ = std::fs::remove_dir_all(dir);
}
