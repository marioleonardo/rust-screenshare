//! Le scelte che si ricordano tra un avvio e l'altro. Il PIN resta fuori apposta, la chiave va nel portachiavi.

use super::shortcuts::{Keys, Shortcuts};
use crate::{caster, login};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use video::{Params, Preset};

const FILE: &str = "finestra.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub params: Params,
    pub remote: bool,
    /// Trasmette al team, se l'accesso è fatto.
    pub team: bool,
    pub server: String,
    pub room: String,
    /// Il server di cui il portachiavi tiene la chiave.
    pub key_for: String,
    pub watch_address: String,
    pub watch_room: String,
    /// Audio del computer e webcam insieme allo schermo.
    pub sound: bool,
    pub camera: Option<String>,
    pub shortcuts: Shortcuts,
    pub last: Option<Last>,
}

/// L'ultima trasmissione al team, per rifarla con un clic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Last {
    pub screen: String,
    pub server: String,
    pub room: Option<String>,
    pub only: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            params: Preset::Text.params(),
            remote: false,
            team: true,
            server: String::new(),
            room: format!("stanza-{}", rand::random_range(1000..10000)),
            key_for: String::new(),
            watch_address: String::new(),
            watch_room: caster::LAN_ROOM.into(),
            sound: false,
            camera: None,
            shortcuts: Shortcuts::default(),
            last: None,
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        let new = std::fs::read(login::folder().join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let old = || std::env::var_os("PROJ_HOME").is_none().then(old_file).flatten();
        new.or_else(|| old().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| parse_old(&t)))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        // Un link incollato contiene il PIN: si salva solo l'indirizzo.
        let mut s = self.clone();
        s.watch_address.truncate(s.watch_address.find('#').unwrap_or(s.watch_address.len()));
        if let Err(e) = login::write(FILE, &serde_json::to_vec_pretty(&s).unwrap()) {
            log::warn!("{e}");
        }
    }
}

/// Dove le teneva la versione 0.3.
fn old_file() -> Option<PathBuf> {
    let name = "Condivisione schermo";
    let dir = match std::env::consts::OS {
        "windows" => dirs::data_dir()?.join(name).join("data"),
        "macos" => dirs::data_dir()?.join(name.replace(' ', "-")),
        _ => dirs::data_dir()?.join(name.to_lowercase().replace(' ', "")),
    };
    Some(dir.join("app.ron"))
}

#[derive(Deserialize)]
struct OldKeys {
    modifiers: OldMods,
    logical_key: Name,
}

/// Il nome di un tasto: era scritto senza virgolette.
struct Name(String);

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Name;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("un tasto")
            }
            fn visit_str<E>(self, s: &str) -> Result<Name, E> {
                Ok(Name(s.into()))
            }
        }
        d.deserialize_identifier(V)
    }
}

#[derive(Deserialize)]
struct OldFour([OldKeys; 4]);

#[derive(Default, Deserialize)]
#[serde(default)]
struct OldMods {
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
}

/// Le scorciatoie si leggono a parte: erano scritte in un altro modo.
#[derive(Deserialize)]
struct OldShortcuts {
    shortcuts: OldFour,
}

fn parse_old(text: &str) -> Option<Settings> {
    let all: HashMap<String, String> = ron::from_str(text).ok()?;
    let app = all.get("app")?;
    #[derive(Deserialize)]
    #[serde(default)]
    struct Old {
        params: Params,
        remote: bool,
        team: bool,
        server: String,
        room: String,
        watch_address: String,
        watch_room: String,
        sound: bool,
        camera: Option<String>,
    }
    impl Default for Old {
        fn default() -> Self {
            let s = Settings::default();
            Old {
                params: s.params,
                remote: s.remote,
                team: s.team,
                server: s.server,
                room: s.room,
                watch_address: s.watch_address,
                watch_room: s.watch_room,
                sound: s.sound,
                camera: s.camera,
            }
        }
    }
    let o: Old = ron::from_str(app).ok()?;
    let one = |k: OldKeys| Keys {
        command: k.modifiers.command,
        ctrl: k.modifiers.ctrl && cfg!(target_os = "macos"),
        alt: k.modifiers.alt,
        shift: k.modifiers.shift,
        key: k.logical_key.0.trim_start_matches("Num").to_uppercase(),
    };
    let keys = ron::from_str::<OldShortcuts>(app).ok().map(|o| o.shortcuts.0.map(one));
    Some(Settings {
        params: o.params,
        remote: o.remote,
        team: o.team,
        server: o.server,
        room: o.room,
        watch_address: o.watch_address,
        watch_room: o.watch_room,
        sound: o.sound,
        camera: o.camera,
        key_for: String::new(),
        shortcuts: keys.map(Shortcuts).unwrap_or_default(),
        last: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn si_ritrovano_le_scelte_della_03() {
        // Scritto dalla 0.3.
        let old = include_str!("vecchie.ron");
        let s = parse_old(old).unwrap();
        assert_eq!((s.server.as_str(), s.room.as_str(), s.sound), ("https://schermo.example.com", "sala-7", true));
        assert_eq!((s.params.fps, s.camera.as_deref()), (24, Some("cam")));
        assert_eq!(s.shortcuts.0[1], Keys { key: "F6".into(), ..Keys::default() });
        assert_eq!(s.shortcuts.0[0], Shortcuts::default().0[0]);
        assert!(parse_old("niente").is_none());
    }
}
