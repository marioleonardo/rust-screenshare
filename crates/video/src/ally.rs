//! Altre aziende, ognuna col suo server, con cui il nostro è collegato.

use crate::chat::Card;
use serde::{Deserialize, Serialize};

/// Quanti messaggi si possono scrivere a chi non ha ancora accettato.
pub const FIRST: u8 = 3;

/// A che punto è la conoscenza con una persona di un'altra azienda.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bond {
    /// L'ho cercata io: deve ancora accettare.
    Asked,
    /// Mi ha scritto: tocca a me accettare o bloccare.
    Asking,
    Open,
    Blocked,
    /// Le due aziende non sono collegate, o io non posso parlare con l'esterno.
    #[default]
    Cut,
}

/// Una persona di un'altra azienda.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outside {
    /// Il nome, con l'azienda tra parentesi.
    pub name: String,
    pub company: String,
    /// Come `mario.rossi@chat.example.com`.
    pub address: String,
    pub bond: Bond,
    pub online: bool,
    pub card: Card,
}

/// Le aziende collegate. Lo vede solo chi amministra.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Links {
    /// L'indirizzo di questo server, da dare all'altra azienda.
    pub here: String,
    /// Per controllare a voce che la chiave sia quella giusta.
    pub code: String,
    pub all: Vec<Link>,
    /// `tag` di chi può parlare con l'esterno. None: tutti.
    pub only: Option<Vec<String>>,
    pub files: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub host: String,
    pub name: String,
    pub code: String,
    pub on: bool,
    /// Se non è attivo, perché.
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Deal {
    /// Il nome lo decide chi aggiunge: l'altro server non può chiamarsi come vuole.
    Add {
        host: String,
        name: String,
    },
    Remove {
        host: String,
    },
    /// Chi può parlare con l'esterno, e se può mandare file.
    Allow {
        only: Option<Vec<String>>,
        files: bool,
    },
}

/// `mario.rossi@chat.example.com` diviso in due, in minuscolo.
pub fn address(s: &str) -> Option<(String, String)> {
    let s = s.trim().to_lowercase();
    let (who, host) = s.split_once('@')?;
    let fine = !who.is_empty() && !host.is_empty() && s.len() <= 300 && !s.contains(char::is_whitespace);
    (fine && !host.contains(['@', '/'])).then(|| (who.into(), host.into()))
}
