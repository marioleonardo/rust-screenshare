//! L'aspetto, uguale nell'app e nel browser: colori, icone, cosa mostrare.

use serde::{Deserialize, Serialize};

macro_rules! choices {
    ($(#[$m:meta])* $name:ident { $($v:ident = $label:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { #[default] $($v),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];

            pub fn label(self) -> &'static str {
                match self { $($name::$v => $label),+ }
            }
        }
    };
}

choices!(Theme { System = "Come il sistema", Light = "Chiaro", Dark = "Scuro" });
choices!(Accent { Violet = "Viola", Blue = "Blu", Green = "Verde", Orange = "Arancio", Pink = "Rosa", Gray = "Grigio" });
choices!(Density { Normal = "Normale", Airy = "Ariosa", Compact = "Compatta" });
choices!(Shape { Bubbles = "Fumetti", Lines = "Righe" });
choices!(Clock { Day = "24 ore", Half = "12 ore" });
choices!(
    /// Pezzi dell'interfaccia che si possono togliere.
    Part {
        Calendar = "Calendario",
        Cast = "Trasmetti",
        Watch = "Guarda",
        Avatars = "Iniziali colorate",
        Previews = "Anteprima dell'ultimo messaggio",
        Quick = "Reazioni rapide",
        Ticks = "Inviato, arrivato, letto",
        Typing = "Chi sta scrivendo",
        Labels = "Nomi sotto le icone",
    }
);

choices!(
    /// Quali conversazioni si vedono nell'elenco.
    Filter { All = "Tutte", Unread = "Da leggere", Groups = "Room", Called = "Menzioni" }
);

choices!(
    /// Come si presenta chi inizia a trasmettere.
    How { Small = "Finestra piccola", Full = "Schermo intero", Banner = "Avviso da cliccare", Nothing = "Niente" }
);

/// Come aprire le trasmissioni, in generale o in una room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opening {
    pub how: How,
    pub sound: bool,
}

choices!(
    /// Cosa si vede in una notifica.
    Show {
        Open = "Il testo, tranne nelle chat cifrate",
        Text = "Sempre il testo",
        Who = "Solo chi scrive",
        Nothing = "Solo che c'è una novità",
    }
);

impl Show {
    /// Accetta anche il vecchio sì o no.
    fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Show, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Old {
            Text(bool),
            Show(Show),
        }
        Ok(match Old::deserialize(d)? {
            Old::Text(true) => Show::Open,
            Old::Text(false) => Show::Who,
            Old::Show(s) => s,
        })
    }

    /// La notifica come la vuole chi la legge.
    pub fn dress(self, n: Note) -> Note {
        let hidden = |title: String| Note { title, text: "Nuovo messaggio".into(), about: n.about };
        match (self, n.about) {
            (Show::Nothing, _) => Note { title: "Rustrovo".into(), text: "C'è una novità".into(), about: n.about },
            (Show::Open, About::Sealed) => Note { text: "Messaggio cifrato".into(), ..n },
            (Show::Who, About::Letter | About::Sealed) => hidden(n.title),
            _ => n,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Letter,
    Sealed,
    Call,
    /// Promemoria, riunioni, ospiti alla porta.
    Event,
}

/// Una notifica.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub text: String,
    pub about: About,
}

impl Note {
    pub fn new(title: impl Into<String>, text: impl Into<String>, about: About) -> Note {
        Note { title: title.into(), text: text.into(), about }
    }
}

impl Filter {
    pub fn keeps(self, group: bool, unread: usize, called: bool) -> bool {
        match self {
            Filter::All => true,
            Filter::Unread => unread > 0,
            Filter::Groups => group,
            Filter::Called => called,
        }
    }
}

/// Quanto un nome somiglia a quello che si cerca: più basso è meglio.
pub fn rank(query: &str, name: &str) -> Option<usize> {
    let (q, n) = (query.trim().to_lowercase(), name.to_lowercase());
    if n.starts_with(&q) {
        return Some(0);
    }
    if n.split_whitespace().any(|w| w.starts_with(&q)) {
        return Some(1);
    }
    n.contains(&q).then_some(2)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub theme: Theme,
    pub accent: Accent,
    pub density: Density,
    pub shape: Shape,
    pub clock: Clock,
    /// Grandezza di tutto, in percentuale.
    pub zoom: u32,
    pub hidden: Vec<Part>,
    /// Invio manda il messaggio; altrimenti va a capo e manda Ctrl+Invio.
    pub enter: bool,
    /// Cosa si vede nelle notifiche.
    #[serde(alias = "preview", deserialize_with = "Show::read")]
    pub show: Show,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            theme: Theme::default(),
            accent: Accent::default(),
            density: Density::default(),
            shape: Shape::default(),
            clock: Clock::default(),
            zoom: 100,
            hidden: Vec::new(),
            enter: true,
            show: Show::default(),
        }
    }
}

impl Look {
    pub const ZOOM: std::ops::RangeInclusive<u32> = 80..=160;

    pub fn shows(&self, p: Part) -> bool {
        !self.hidden.contains(&p)
    }

    pub fn set(&mut self, p: Part, on: bool) {
        self.hidden.retain(|h| *h != p);
        if !on {
            self.hidden.push(p);
        }
    }
}

pub type Rgb = [u8; 3];

/// I colori di un tema.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub back: Rgb,
    pub card: Rgb,
    /// La barra delle sezioni e l'elenco delle conversazioni.
    pub side: Rgb,
    pub line: Rgb,
    pub text: Rgb,
    pub soft: Rgb,
    pub accent: Rgb,
    /// Testo sopra il colore principale.
    pub on: Rgb,
    pub danger: Rgb,
}

impl Accent {
    pub fn colors(self, dark: bool) -> Colors {
        let (light, bright) = match self {
            Accent::Blue => ([0x1f, 0x5f, 0xd0], [0x7f, 0xb0, 0xff]),
            Accent::Violet => ([0x4f, 0x52, 0xb2], [0xa6, 0xa9, 0xff]),
            Accent::Green => ([0x15, 0x6f, 0x42], [0x6b, 0xd1, 0x9a]),
            Accent::Orange => ([0xa3, 0x4a, 0x08], [0xff, 0xb0, 0x70]),
            Accent::Pink => ([0xad, 0x25, 0x64], [0xff, 0x94, 0xbf]),
            Accent::Gray => ([0x47, 0x51, 0x5f], [0xb6, 0xc1, 0xce]),
        };
        if dark {
            Colors {
                back: [0x1b, 0x1b, 0x1f],
                card: [0x27, 0x27, 0x2d],
                side: [0x12, 0x12, 0x15],
                line: [0x37, 0x37, 0x40],
                text: [0xe8, 0xea, 0xed],
                soft: [0xa3, 0xaa, 0xb5],
                accent: bright,
                on: [0x10, 0x16, 0x22],
                danger: [0xb3, 0x26, 0x1e],
            }
        } else {
            Colors {
                back: [0xf7, 0xf7, 0xf9],
                card: [0xff, 0xff, 0xff],
                side: [0xeb, 0xeb, 0xf0],
                line: [0xd9, 0xd9, 0xe1],
                text: [0x1b, 0x1f, 0x26],
                soft: [0x56, 0x5e, 0x6a],
                accent: light,
                on: [0xff, 0xff, 0xff],
                danger: [0xb3, 0x26, 0x1e],
            }
        }
    }
}

/// Il colore delle iniziali di una persona: sempre lo stesso, leggibile sotto il bianco.
pub fn tint(tag: &str) -> Rgb {
    const ALL: [Rgb; 8] = [
        [0x1f, 0x5f, 0xb0],
        [0x5b, 0x3f, 0xb4],
        [0x15, 0x6f, 0x42],
        [0x9a, 0x46, 0x08],
        [0xa3, 0x25, 0x5e],
        [0x0f, 0x6a, 0x78],
        [0x7a, 0x3a, 0x92],
        [0x5a, 0x5f, 0x1c],
    ];
    let n = tag.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b.into()));
    ALL[n as usize % ALL.len()]
}

/// I tasti veloci uguali in app e web. Sul Mac "Ctrl" è Cmd.
pub const KEYS: [(&str, &str); 7] = [
    ("Ctrl+K", "Cerca o vai a…"),
    ("Alt+↓", "Prossima chat da leggere"),
    ("Alt+1, 2, 3…", "Cambia sezione"),
    ("Ctrl+/", "Questo elenco"),
    ("Ctrl+D", "In chiamata: microfono"),
    ("Ctrl+E", "In chiamata: webcam"),
    ("Ctrl+Alt+H", "In chiamata: alza la mano"),
];

/// "Anna Prova" → "AP".
pub fn initials(name: &str) -> String {
    // Il nome dell'azienda, tra parentesi, non conta.
    let mut w = name
        .split(" (")
        .next()
        .unwrap_or(name)
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()));
    let first = w.next().unwrap_or('?');
    first.to_uppercase().chain(w.next_back().into_iter().flat_map(char::to_uppercase)).collect()
}

/// Le sezioni dell'app, nell'ordine in cui si vedono.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Team,
    Chat,
    Calendar,
    Cast,
    Watch,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 6] = [Tab::Team, Tab::Chat, Tab::Calendar, Tab::Cast, Tab::Watch, Tab::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Team => "Team",
            Tab::Chat => "Chat",
            Tab::Calendar => "Calendario",
            Tab::Cast => "Trasmetti",
            Tab::Watch => "Guarda",
            Tab::Settings => "Impostazioni",
        }
    }

    pub fn shown(self, l: &Look) -> bool {
        match self {
            Tab::Calendar => l.shows(Part::Calendar),
            Tab::Cast => l.shows(Part::Cast),
            Tab::Watch => l.shows(Part::Watch),
            _ => true,
        }
    }

    /// Il disegno, in un quadrato di 24.
    pub fn icon(self) -> &'static [Stroke] {
        use Stroke::*;
        match self {
            Tab::Team => &[
                Ring(9.0, 8.0, 3.5),
                Line(&[(2.5, 20.0), (3.2, 16.6), (5.8, 14.6), (9.0, 14.0), (12.2, 14.6), (14.8, 16.6), (15.5, 20.0)]),
                Line(&[(15.5, 4.8), (17.8, 6.0), (18.4, 8.2), (17.6, 10.4), (15.5, 11.4)]),
                Line(&[(17.6, 14.6), (20.2, 16.6), (21.5, 20.0)]),
            ],
            Tab::Chat => &[
                Line(&[
                    (3.0, 4.0),
                    (21.0, 4.0),
                    (21.0, 17.0),
                    (11.0, 17.0),
                    (6.5, 21.0),
                    (6.5, 17.0),
                    (3.0, 17.0),
                    (3.0, 4.0),
                ]),
                Line(&[(7.0, 8.8), (17.0, 8.8)]),
                Line(&[(7.0, 12.4), (13.5, 12.4)]),
            ],
            Tab::Calendar => &[
                Line(&[(3.5, 5.0), (20.5, 5.0), (20.5, 20.5), (3.5, 20.5), (3.5, 5.0)]),
                Line(&[(3.5, 10.0), (20.5, 10.0)]),
                Line(&[(8.0, 2.5), (8.0, 6.5)]),
                Line(&[(16.0, 2.5), (16.0, 6.5)]),
            ],
            Tab::Cast => &[
                Line(&[(2.5, 4.0), (21.5, 4.0), (21.5, 17.0), (2.5, 17.0), (2.5, 4.0)]),
                Line(&[(8.0, 20.5), (16.0, 20.5)]),
                Line(&[(12.0, 14.0), (12.0, 7.5)]),
                Line(&[(9.0, 10.2), (12.0, 7.2), (15.0, 10.2)]),
            ],
            Tab::Watch => &[
                Line(&[(2.5, 4.0), (21.5, 4.0), (21.5, 17.0), (2.5, 17.0), (2.5, 4.0)]),
                Line(&[(8.0, 20.5), (16.0, 20.5)]),
                Line(&[(10.0, 7.4), (10.0, 13.6), (15.0, 10.5), (10.0, 7.4)]),
            ],
            Tab::Settings => &[
                Line(&[(3.0, 6.5), (12.5, 6.5)]),
                Ring(15.0, 6.5, 2.5),
                Line(&[(17.5, 6.5), (21.0, 6.5)]),
                Line(&[(3.0, 17.5), (6.5, 17.5)]),
                Ring(9.0, 17.5, 2.5),
                Line(&[(11.5, 17.5), (21.0, 17.5)]),
            ],
        }
    }
}

/// I comandi con un disegno.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    New,
    Call,
    Hang,
    Mic,
    Muted,
    Sound,
    Deaf,
    Hand,
    Emoji,
    Captions,
    Contact,
    Clip,
    Poll,
    Send,
    More,
    Reply,
    Back,
    Lock,
    Camera,
    Board,
    Rooms,
    Direct,
    Clock,
    Play,
    Stop,
    Record,
    Tasks,
}

impl Icon {
    pub fn strokes(self) -> &'static [Stroke] {
        use Stroke::*;
        const PHONE: &[(f32, f32)] = &[
            (5.0, 3.5),
            (9.0, 3.5),
            (10.5, 8.5),
            (8.2, 10.4),
            (13.6, 15.8),
            (15.5, 13.5),
            (20.5, 15.0),
            (20.5, 19.0),
            (18.5, 20.5),
            (13.0, 19.2),
            (7.5, 15.5),
            (4.6, 10.5),
            (3.5, 5.5),
            (5.0, 3.5),
        ];
        const HORN: &[(f32, f32)] = &[
            (2.5, 13.0),
            (5.5, 9.8),
            (12.0, 8.3),
            (18.5, 9.8),
            (21.5, 13.0),
            (20.5, 16.0),
            (16.0, 14.8),
            (15.6, 12.2),
            (8.4, 12.2),
            (8.0, 14.8),
            (3.5, 16.0),
            (2.5, 13.0),
        ];
        const CAPSULE: &[(f32, f32)] = &[
            (9.0, 5.5),
            (10.0, 3.6),
            (12.0, 2.8),
            (14.0, 3.6),
            (15.0, 5.5),
            (15.0, 11.5),
            (14.0, 13.4),
            (12.0, 14.2),
            (10.0, 13.4),
            (9.0, 11.5),
            (9.0, 5.5),
        ];
        const CUP: &[(f32, f32)] =
            &[(5.5, 11.0), (6.3, 14.5), (8.6, 17.0), (12.0, 17.9), (15.4, 17.0), (17.7, 14.5), (18.5, 11.0)];
        const STEM: &[(f32, f32)] = &[(12.0, 18.0), (12.0, 21.5)];
        const SPEAKER: &[(f32, f32)] =
            &[(3.5, 9.5), (7.5, 9.5), (12.0, 5.0), (12.0, 19.0), (7.5, 14.5), (3.5, 14.5), (3.5, 9.5)];
        match self {
            Icon::Sound => &[
                Line(SPEAKER),
                Line(&[(15.5, 9.0), (16.8, 12.0), (15.5, 15.0)]),
                Line(&[(18.3, 6.5), (20.5, 12.0), (18.3, 17.5)]),
            ],
            Icon::Tasks => &[
                Line(&[(3.5, 6.5), (5.2, 8.2), (8.2, 4.8)]),
                Line(&[(3.5, 16.5), (5.2, 18.2), (8.2, 14.8)]),
                Line(&[(12.0, 6.5), (20.5, 6.5)]),
                Line(&[(12.0, 16.5), (20.5, 16.5)]),
            ],
            Icon::Record => &[Ring(12.0, 12.0, 8.5), Ring(12.0, 12.0, 3.0)],
            Icon::Deaf => &[Line(SPEAKER), Line(&[(15.5, 9.5), (20.5, 14.5)]), Line(&[(20.5, 9.5), (15.5, 14.5)])],
            Icon::Search => &[Ring(10.5, 10.5, 6.5), Line(&[(15.3, 15.3), (21.0, 21.0)])],
            Icon::New => &[Line(&[(12.0, 4.5), (12.0, 19.5)]), Line(&[(4.5, 12.0), (19.5, 12.0)])],
            Icon::Call => &[Line(PHONE)],
            Icon::Hang => &[Line(HORN)],
            Icon::Mic => &[Line(CAPSULE), Line(CUP), Line(STEM)],
            Icon::Muted => &[Line(CAPSULE), Line(CUP), Line(STEM), Line(&[(4.0, 3.5), (20.0, 20.5)])],
            Icon::Hand => &[Line(&[
                (8.0, 13.5),
                (8.0, 5.5),
                (10.3, 5.5),
                (10.3, 11.0),
                (10.3, 3.5),
                (12.7, 3.5),
                (12.7, 11.0),
                (12.7, 4.5),
                (15.0, 4.5),
                (15.0, 11.5),
                (15.0, 7.0),
                (17.3, 7.0),
                (17.3, 15.5),
                (15.5, 20.0),
                (10.5, 20.5),
                (7.5, 18.0),
                (4.0, 12.5),
                (5.7, 11.3),
                (8.0, 13.5),
            ])],
            Icon::Emoji => &[
                Ring(12.0, 12.0, 9.0),
                Ring(9.0, 9.8, 0.7),
                Ring(15.0, 9.8, 0.7),
                Line(&[(7.8, 14.0), (9.5, 16.0), (12.0, 16.8), (14.5, 16.0), (16.2, 14.0)]),
            ],
            Icon::Captions => &[
                Line(&[(3.0, 5.0), (21.0, 5.0), (21.0, 19.0), (3.0, 19.0), (3.0, 5.0)]),
                Line(&[(6.5, 11.5), (10.0, 11.5)]),
                Line(&[(13.0, 11.5), (17.5, 11.5)]),
                Line(&[(6.5, 15.0), (12.5, 15.0)]),
                Line(&[(15.5, 15.0), (17.5, 15.0)]),
            ],
            Icon::Contact => &[
                Line(&[(4.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0), (4.0, 4.0)]),
                Ring(12.0, 10.0, 2.8),
                Line(&[(7.5, 20.0), (8.0, 17.0), (10.0, 15.6), (14.0, 15.6), (16.0, 17.0), (16.5, 20.0)]),
                Line(&[(9.0, 1.8), (9.0, 4.0)]),
                Line(&[(15.0, 1.8), (15.0, 4.0)]),
            ],
            Icon::Clip => &[Line(&[
                (19.5, 11.0),
                (11.5, 19.0),
                (8.3, 20.0),
                (5.3, 18.6),
                (4.2, 15.6),
                (5.3, 12.8),
                (13.3, 4.8),
                (15.6, 4.1),
                (17.8, 5.2),
                (18.6, 7.4),
                (17.8, 9.4),
                (10.4, 16.8),
                (8.6, 16.6),
                (8.0, 14.8),
                (14.6, 8.2),
            ])],
            Icon::Poll => &[
                Line(&[(5.0, 20.0), (5.0, 11.0)]),
                Line(&[(12.0, 20.0), (12.0, 4.0)]),
                Line(&[(19.0, 20.0), (19.0, 14.0)]),
            ],
            Icon::Send => &[
                Line(&[(3.5, 4.0), (21.0, 12.0), (3.5, 20.0), (6.2, 12.0), (3.5, 4.0)]),
                Line(&[(6.2, 12.0), (13.0, 12.0)]),
            ],
            Icon::More => &[Ring(5.5, 12.0, 1.0), Ring(12.0, 12.0, 1.0), Ring(18.5, 12.0, 1.0)],
            Icon::Reply => &[
                Line(&[(9.5, 5.0), (4.0, 10.5), (9.5, 16.0)]),
                Line(&[(4.0, 10.5), (14.0, 10.5), (18.5, 12.5), (20.0, 19.0)]),
            ],
            Icon::Back => &[Line(&[(14.5, 5.0), (7.5, 12.0), (14.5, 19.0)])],
            Icon::Camera => &[
                Line(&[(3.0, 6.5), (15.5, 6.5), (15.5, 17.5), (3.0, 17.5), (3.0, 6.5)]),
                Line(&[(15.5, 10.5), (21.0, 7.5), (21.0, 16.5), (15.5, 13.5)]),
            ],
            Icon::Board => &[
                Line(&[(3.0, 4.5), (21.0, 4.5), (21.0, 17.0), (3.0, 17.0), (3.0, 4.5)]),
                Line(&[(6.5, 13.0), (9.0, 8.5), (12.0, 13.0), (15.0, 9.0), (17.5, 11.0)]),
                Line(&[(8.0, 20.5), (16.0, 20.5)]),
            ],
            // Due punti e la strada che li unisce.
            Icon::Direct => &[
                Ring(5.5, 17.5, 2.5),
                Ring(18.5, 6.5, 2.5),
                Line(&[(5.5, 15.0), (5.5, 9.0), (8.0, 6.5), (12.5, 6.5)]),
                Line(&[(18.5, 9.0), (18.5, 15.0), (16.0, 17.5), (11.5, 17.5)]),
            ],
            Icon::Rooms => &[
                Line(&[(3.5, 3.5), (10.5, 3.5), (10.5, 10.5), (3.5, 10.5), (3.5, 3.5)]),
                Line(&[(13.5, 3.5), (20.5, 3.5), (20.5, 10.5), (13.5, 10.5), (13.5, 3.5)]),
                Line(&[(8.5, 13.5), (15.5, 13.5), (15.5, 20.5), (8.5, 20.5), (8.5, 13.5)]),
            ],
            Icon::Play => &[Line(&[(7.0, 4.5), (7.0, 19.5), (19.0, 12.0), (7.0, 4.5)])],
            Icon::Stop => &[Line(&[(6.0, 6.0), (18.0, 6.0), (18.0, 18.0), (6.0, 18.0), (6.0, 6.0)])],
            Icon::Clock => &[Ring(12.0, 12.0, 8.5), Line(&[(12.0, 7.0), (12.0, 12.0), (15.5, 14.0)])],
            Icon::Lock => &[
                Line(&[(5.0, 10.5), (19.0, 10.5), (19.0, 20.5), (5.0, 20.5), (5.0, 10.5)]),
                Line(&[(8.0, 10.5), (8.0, 7.0), (9.5, 4.3), (12.0, 3.4), (14.5, 4.3), (16.0, 7.0), (16.0, 10.5)]),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stroke {
    Line(&'static [(f32, f32)]),
    /// Centro e raggio.
    Ring(f32, f32, f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contrasto secondo le WCAG.
    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let l = |c: Rgb| {
            let f = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]) + 0.05
        };
        l(a).max(l(b)) / l(a).min(l(b))
    }

    #[test]
    fn tutto_si_legge() {
        for a in Accent::ALL {
            for dark in [false, true] {
                let c = a.colors(dark);
                for back in [c.back, c.card, c.side] {
                    for text in [c.text, c.soft, c.accent] {
                        assert!(contrast(text, back) >= 4.5, "{a:?} {dark} {text:?} su {back:?}");
                    }
                }
                assert!(contrast(c.on, c.accent) >= 4.5 && contrast([255; 3], c.danger) >= 4.5, "{a:?} {dark}");
            }
        }
        for t in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
            assert!(contrast([255; 3], tint(t)) >= 4.5);
        }
    }

    #[test]
    fn prima_chi_somiglia_di_piu() {
        assert_eq!(rank("an", "Anna Prova"), Some(0));
        assert_eq!(rank("PRO", "Anna Prova"), Some(1));
        assert_eq!((rank("ova", "Anna Prova"), rank("x", "Anna Prova")), (Some(2), None));
        assert!(Filter::Unread.keeps(false, 1, false) && !Filter::Groups.keeps(false, 1, true));
    }

    #[test]
    fn preferenze_e_iniziali() {
        let mut l = Look::default();
        l.set(Part::Cast, false);
        assert!(!Tab::Cast.shown(&l) && Tab::Settings.shown(&l));
        let back: Look = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        assert_eq!(serde_json::from_str::<Look>(r#"{"zoom":120}"#).unwrap().zoom, 120);
        assert_eq!(
            (initials("anna Prova").as_str(), initials("Bruno").as_str(), initials("").as_str()),
            ("AP", "B", "?")
        );
    }
}
