//! Gestire le persone di un'organizzazione da dentro il programma.

use serde::{Deserialize, Serialize};

/// Cosa chiede un amministratore. `org` vuota: la sua.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Act {
    List {
        org: String,
    },
    AddPerson {
        org: String,
        name: String,
        surname: String,
        email: String,
        admin: bool,
    },
    /// Rimanda l'invito per posta.
    Invite {
        org: String,
        user: String,
    },
    SetAdmin {
        org: String,
        user: String,
        on: bool,
    },
    Active {
        org: String,
        user: String,
        on: bool,
    },
    /// `confirm`: il nome, scritto a mano.
    Remove {
        org: String,
        user: String,
        confirm: String,
    },
    AddCompany {
        name: String,
    },
    RemoveCompany {
        org: String,
        confirm: String,
    },
}

impl Act {
    pub fn org(&self) -> &str {
        match self {
            Act::List { org }
            | Act::AddPerson { org, .. }
            | Act::Invite { org, .. }
            | Act::SetAdmin { org, .. }
            | Act::Active { org, .. }
            | Act::Remove { org, .. }
            | Act::RemoveCompany { org, .. } => org,
            Act::AddCompany { .. } => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Company {
    pub id: String,
    pub name: String,
    /// Quella che possiede il progetto: non si elimina.
    pub main: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub email: String,
    pub admin: bool,
    /// Ha il ruolo per entrare.
    pub enters: bool,
    pub active: bool,
    /// Non ha ancora accettato l'invito.
    pub waiting: bool,
    /// Non si può toccare da qui: sono io, o amministra Zitadel.
    pub locked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Desk {
    /// Può creare ed eliminare organizzazioni.
    pub owner: bool,
    /// L'organizzazione mostrata.
    pub org: String,
    /// Vuoto per chi gestisce solo la sua.
    pub companies: Vec<Company>,
    pub people: Vec<Member>,
}
