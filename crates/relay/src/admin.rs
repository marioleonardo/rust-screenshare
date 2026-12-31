//! Le organizzazioni di Zitadel, gestite da dentro il programma.
//!
//! La chiave resta qui: chi chiede manda solo cosa vuole fare. A ogni richiesta si ricontrolla chi è,
//! e che la persona o l'organizzazione toccata sia davvero una di quelle che gli spettano.

use crate::oidc::{Rank, User};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use video::admin::{Act, Company, Desk, Member};

/// Quante persone e organizzazioni si elencano.
const MOST: usize = 500;

#[derive(Clone, Debug)]
pub struct Zitadel {
    /// Token di un account di servizio.
    pub token: crate::Secret,
    /// Il progetto che contiene le app e i ruoli.
    pub project: String,
}

pub struct Admin {
    issuer: String,
    cfg: Zitadel,
    /// Ruolo per entrare, se serve, e ruolo di chi amministra.
    role: Option<String>,
    admin: String,
    owner: String,
    http: reqwest::Client,
    /// Una modifica alla volta: due insieme potrebbero leggere ruoli già vecchi.
    turn: tokio::sync::Mutex<()>,
    log: Option<PathBuf>,
    writing: Mutex<()>,
}

/// Cosa è cambiato per chi è collegato adesso.
pub enum Change {
    /// Deve rientrare, se può.
    Out {
        org: String,
        sub: String,
        forever: bool,
    },
    Rank {
        org: String,
        sub: String,
        admin: bool,
    },
    Gone {
        org: String,
    },
}

type Result<T> = std::result::Result<T, String>;

fn clean(s: &str, what: &str) -> Result<String> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > 80 || s.chars().any(char::is_control) {
        return Err(format!("{what} non va bene"));
    }
    Ok(s.into())
}

/// Gli identificativi finiscono negli indirizzi: solo cifre e lettere.
fn id(s: &str) -> Result<&str> {
    let ok = !s.is_empty() && s.len() <= 200 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    ok.then_some(s).ok_or_else(|| "richiesta non valida".into())
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}

impl Admin {
    pub fn new(oidc: &crate::oidc::Oidc, cfg: Zitadel, data: Option<&PathBuf>) -> Admin {
        Admin {
            issuer: oidc.issuer.trim_end_matches('/').into(),
            cfg,
            role: oidc.role.clone(),
            admin: oidc.admin.clone(),
            owner: oidc.owner.clone(),
            http: crate::oidc::http(),
            turn: tokio::sync::Mutex::default(),
            log: data.map(|d| d.join("registro.log")),
            writing: Mutex::default(),
        }
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Value) -> Result<Value> {
        let r = self.http.request(method, format!("{}{path}", self.issuer)).bearer_auth(&self.cfg.token.0);
        let r = r.json(&body).send().await.map_err(|_| "Zitadel non risponde: riprova tra poco".to_string())?;
        let status = r.status().as_u16();
        let v: Value = r.json().await.unwrap_or_default();
        if status < 300 {
            return Ok(v);
        }
        // Il testo di Zitadel resta nel registro del server: può dire più del dovuto.
        let code = v["details"][0]["id"].as_str().unwrap_or_default();
        eprintln!("zitadel: {} risponde {status} {code}", path.split('?').next().unwrap_or_default());
        Err(match status {
            401 => "il token di Zitadel sul server non vale più".into(),
            403 => "al token di Zitadel sul server manca un permesso".into(),
            404 => "non c'è più: aggiorna l'elenco".into(),
            409 => "esiste già".into(),
            429 => "troppe richieste: riprova tra poco".into(),
            _ => format!("Zitadel non accetta la richiesta ({status})"),
        })
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.call(reqwest::Method::POST, path, body).await
    }

    async fn project(&self, method: &str, body: Value) -> Result<Value> {
        self.post(&format!("/zitadel.project.v2.ProjectService/{method}"), body).await
    }

    async fn roles(&self, method: &str, body: Value) -> Result<Value> {
        self.post(&format!("/zitadel.authorization.v2.AuthorizationService/{method}"), body).await
    }

    /// L'organizzazione che possiede il progetto: è quella di chi gestisce tutto.
    async fn home(&self) -> Result<String> {
        let v = self.project("GetProject", json!({ "projectId": self.cfg.project })).await?;
        let org = text(&v["project"]["organizationId"]);
        if org.is_empty() {
            return Err("ZITADEL_PROJECT non è un progetto di Zitadel".into());
        }
        Ok(org)
    }

    /// Le organizzazioni che usano questo programma, non tutte quelle di Zitadel.
    async fn companies(&self, home: &str) -> Result<Vec<Company>> {
        let page = json!({ "limit": MOST });
        let filters = json!([{ "inProjectIdsFilter": { "ids": [self.cfg.project] } }]);
        let mut out = vec![Company { id: home.into(), name: String::new(), main: true }];
        let name = json!({ "queries": [{ "idQuery": { "id": home } }] });
        let v = self.post("/v2/organizations/_search", name).await?;
        out[0].name = text(&v["result"][0]["name"]);
        let v = self.project("ListProjectGrants", json!({ "pagination": page, "filters": filters })).await?;
        for g in v["projectGrants"].as_array().into_iter().flatten() {
            // Non ci si fida del filtro: da qui si decide cosa si può cancellare.
            let org = text(&g["grantedOrganizationId"]);
            if g["projectId"] == self.cfg.project.as_str() && !org.is_empty() && org != home {
                out.push(Company { id: org, name: text(&g["grantedOrganizationName"]), main: false });
            }
        }
        out[1..].sort_by_key(|c| c.name.to_lowercase());
        Ok(out)
    }

    /// Per ogni persona, il suo permesso nel progetto e i ruoli.
    async fn grants(&self, org: &str, user: Option<&str>) -> Result<Vec<(String, String, Vec<String>)>> {
        let mut filters =
            vec![json!({ "projectId": { "id": self.cfg.project } }), json!({ "organizationId": { "id": org } })];
        if let Some(u) = user {
            filters.push(json!({ "inUserIds": { "ids": [u] } }));
        }
        let q = json!({ "pagination": { "limit": MOST }, "filters": filters });
        let v = self.roles("ListAuthorizations", q).await?;
        let all = v["authorizations"].as_array().into_iter().flatten();
        let ours = all.filter(|a| a["project"]["id"] == self.cfg.project.as_str() && a["organization"]["id"] == org);
        let keys = |a: &Value| a["roles"].as_array().into_iter().flatten().map(|r| text(&r["key"])).collect();
        let list = ours.map(|a| (text(&a["user"]["id"]), text(&a["id"]), keys(a)));
        Ok(list.filter(|g| user.is_none_or(|u| u == g.0)).collect())
    }

    /// Chi ha incarichi dentro Zitadel si gestisce solo da lì.
    async fn keepers(&self, user: Option<&str>) -> Result<Vec<String>> {
        let path = "/zitadel.internal_permission.v2.InternalPermissionService/ListAdministrators";
        let only: Vec<Value> = user.iter().map(|u| json!({ "inUserIdsFilter": { "ids": [u] } })).collect();
        let v = self.post(path, json!({ "pagination": { "limit": MOST }, "filters": only })).await?;
        Ok(v["administrators"].as_array().into_iter().flatten().map(|a| text(&a["user"]["id"])).collect())
    }

    /// Tutte, o solo quella indicata.
    async fn people(&self, me: &User, org: &str, user: Option<&str>) -> Result<Vec<Member>> {
        let mut only = vec![
            json!({ "organizationIdQuery": { "organizationId": org } }),
            json!({ "typeQuery": { "type": "TYPE_HUMAN" } }),
        ];
        only.extend(user.map(|u| json!({ "inUserIdsQuery": { "userIds": [u] } })));
        let q = json!({ "query": { "limit": MOST }, "queries": only });
        let (users, grants, keepers) =
            tokio::try_join!(self.post("/v2/users", q), self.grants(org, user), self.keepers(user))?;
        let mut out = Vec::new();
        for u in users["result"].as_array().into_iter().flatten().filter(|u| u["details"]["resourceOwner"] == org) {
            let id = text(&u["userId"]);
            let roles = grants.iter().filter(|g| g.0 == id).flat_map(|g| &g.2);
            let has = |r: &str| roles.clone().any(|k| k == r);
            let owner = has(&self.owner);
            out.push(Member {
                name: text(&u["human"]["profile"]["displayName"]),
                email: text(&u["human"]["email"]["email"]),
                admin: has(&self.admin) || owner,
                enters: self.role.as_deref().is_none_or(has),
                active: u["state"] == "USER_STATE_ACTIVE",
                waiting: u["human"]["email"]["isVerified"] != true,
                locked: id == me.sub || keepers.contains(&id) || owner && me.rank < Rank::Owner,
                id,
            });
        }
        out.sort_by_key(|m| m.name.to_lowercase());
        Ok(out)
    }

    /// La persona su cui si vuole agire: dev'essere di quell'organizzazione, e non più in alto di chi chiede.
    async fn target(&self, me: &User, org: &str, user: &str) -> Result<Member> {
        let user = id(user)?;
        let found = self.people(me, org, Some(user)).await?.into_iter().find(|m| m.id == user);
        let m = found.ok_or("questa persona non è nella tua organizzazione")?;
        if m.id == me.sub {
            return Err("non puoi farlo su di te: chiedilo a un altro amministratore".into());
        }
        if m.locked {
            return Err("questa persona amministra Zitadel: si gestisce solo da lì".into());
        }
        Ok(m)
    }

    async fn give(&self, org: &str, user: &str, admin: bool) -> Result<()> {
        let now = self.grants(org, Some(user)).await?.into_iter().next();
        let mut keys = now.as_ref().map(|g| g.2.clone()).unwrap_or_default();
        keys.retain(|k| *k != self.admin);
        keys.extend(self.role.iter().filter(|r| now.is_none() && **r != self.admin).cloned());
        if admin {
            keys.push(self.admin.clone());
        }
        match now {
            Some((_, grant, _)) if keys.is_empty() => self.roles("DeleteAuthorization", json!({ "id": grant })).await?,
            Some((_, grant, _)) => self.roles("UpdateAuthorization", json!({ "id": grant, "roleKeys": keys })).await?,
            None if keys.is_empty() => return Ok(()),
            None => {
                let g =
                    json!({ "userId": user, "projectId": self.cfg.project, "organizationId": org, "roleKeys": keys });
                self.roles("CreateAuthorization", g).await?
            }
        };
        Ok(())
    }

    async fn invite(&self, user: &str) -> Result<()> {
        let mail = json!({ "sendCode": { "applicationName": "Rustrovo" } });
        self.post(&format!("/v2/users/{user}/invite_code"), mail).await.map(drop)
    }

    /// Chi, cosa, su chi: solo identificativi, mai nomi o indirizzi.
    fn note(&self, me: &User, what: &str, org: &str, on: &str) {
        let line = format!("{} {} {what} organizzazione={org} su={on}", crate::team::now() / 1000, me.sub);
        println!("registro: {line}");
        let Some(path) = &self.log else { return };
        let _one = self.writing.lock().unwrap();
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path);
        if let Err(e) = file.and_then(|mut f| writeln!(f, "{line}")) {
            eprintln!("registro: {e}");
        }
    }

    /// Fa quello che si chiede. Il testo è per chi l'ha chiesto.
    pub async fn act(&self, me: &User, act: Act) -> Result<(String, Option<Change>)> {
        if me.rank == Rank::Member {
            return Err("serve un amministratore".into());
        }
        let _turn = self.turn.lock().await;
        let home = self.home().await?;
        let owner = self.owns(me, &home);
        let org = match act.org() {
            "" => me.org.clone(),
            o => id(o)?.to_string(),
        };
        if org != me.org {
            if !owner {
                return Err("puoi gestire solo la tua organizzazione".into());
            }
            if !self.companies(&home).await?.iter().any(|c| c.id == org) {
                return Err("questa organizzazione non usa Rustrovo".into());
            }
        }
        let out = |user: String, forever| Some(Change::Out { org: org.clone(), sub: user, forever });
        let sent = |e: String| format!("l'invito non parte: {e}");
        match act {
            Act::List { .. } => Ok((String::new(), None)),
            Act::AddPerson { name, surname, email, admin, .. } => {
                let (name, surname) = (clean(&name, "il nome")?, clean(&surname, "il cognome")?);
                let email = email.trim().to_lowercase();
                if !crate::mail::valid(&email) {
                    return Err("l'indirizzo non va bene".into());
                }
                // `returnCode`: la conferma arriva con l'invito, non in un secondo messaggio.
                let u = json!({
                    "organizationId": org,
                    "username": email,
                    "human": {
                        "profile": { "givenName": name, "familyName": surname },
                        "email": { "email": email, "returnCode": {} },
                    },
                });
                let made = self.post("/v2/users/new", u).await.map_err(|e| match e.as_str() {
                    "esiste già" => "c'è già una persona con questo indirizzo".into(),
                    _ => e,
                })?;
                let user = text(&made["id"]);
                self.note(me, "crea-persona", &org, &user);
                self.give(&org, id(&user)?, admin).await.map_err(|e| format!("creata, ma senza permessi: {e}"))?;
                self.invite(&user).await.map_err(|e| format!("creata, ma {}", sent(e)))?;
                Ok((format!("{name} riceverà un invito per posta."), None))
            }
            Act::Invite { user, .. } => {
                let m = self.target(me, &org, &user).await?;
                self.invite(&m.id).await.map_err(sent)?;
                self.note(me, "invita", &org, &m.id);
                Ok((format!("Invito mandato di nuovo a {}.", m.name), None))
            }
            Act::SetAdmin { user, on, .. } => {
                let m = self.target(me, &org, &user).await?;
                self.give(&org, &m.id, on).await?;
                self.note(me, if on { "nomina" } else { "toglie-nomina" }, &org, &m.id);
                let now = if on { "è amministratore" } else { "non è più amministratore" };
                Ok((format!("{} {now}.", m.name), Some(Change::Rank { org, sub: m.id, admin: on })))
            }
            Act::Active { user, on, .. } => {
                let m = self.target(me, &org, &user).await?;
                let what = if on { "reactivate" } else { "deactivate" };
                self.post(&format!("/v2/users/{}/{what}", m.id), json!({})).await?;
                self.note(me, if on { "riattiva" } else { "disattiva" }, &org, &m.id);
                let now = if on { "può entrare di nuovo" } else { "non può più entrare" };
                Ok((format!("{} {now}.", m.name), (!on).then(|| out(m.id, false)).flatten()))
            }
            Act::Remove { user, confirm, .. } => {
                let m = self.target(me, &org, &user).await?;
                if confirm.trim() != m.name {
                    return Err("per eliminare scrivi il nome esatto".into());
                }
                self.call(reqwest::Method::DELETE, &format!("/v2/users/{}", m.id), json!({})).await?;
                self.note(me, "elimina-persona", &org, &m.id);
                Ok((format!("{} non c'è più.", m.name), out(m.id, true)))
            }
            _ if !owner => Err("serve chi gestisce tutte le organizzazioni".into()),
            Act::AddCompany { name } => {
                let name = clean(&name, "il nome")?;
                let made = self.post("/v2/organizations", json!({ "name": name })).await?;
                let new = text(&made["organizationId"]);
                id(&new)?;
                // Chi gestisce tutto non si concede: resta solo nell'organizzazione principale.
                let mut keys = vec![self.admin.clone()];
                keys.extend(self.role.clone().filter(|r| *r != self.admin && *r != self.owner));
                let g = json!({ "projectId": self.cfg.project, "grantedOrganizationId": new, "roleKeys": keys });
                if let Err(e) = self.project("CreateProjectGrant", g).await {
                    // Appena nata e vuota: meglio non lasciarla a metà.
                    let _ = self.call(reqwest::Method::DELETE, &format!("/v2/organizations/{new}"), json!({})).await;
                    return Err(format!("{e} (nel progetto ci sono i ruoli {}?)", keys.join(" e ")));
                }
                self.note(me, "crea-organizzazione", &new, "-");
                Ok((format!("{name} è pronta: aggiungi il suo primo amministratore."), None))
            }
            Act::RemoveCompany { confirm, .. } => {
                let all = self.companies(&home).await?;
                let c = all.iter().find(|c| c.id == org).filter(|c| !c.main && c.id != me.org);
                let c = c.ok_or("questa organizzazione non si può eliminare")?;
                if confirm.trim() != c.name {
                    return Err("per eliminare scrivi il nome esatto".into());
                }
                self.call(reqwest::Method::DELETE, &format!("/v2/organizations/{org}"), json!({})).await?;
                self.note(me, "elimina-organizzazione", &org, "-");
                Ok((format!("{} non c'è più.", c.name), Some(Change::Gone { org })))
            }
        }
    }

    /// Il ruolo più alto vale solo per chi è dell'organizzazione che possiede il progetto.
    fn owns(&self, me: &User, home: &str) -> bool {
        me.rank == Rank::Owner && me.org == home
    }

    /// Quello che si vede nella pagina, per l'organizzazione scelta (vuota = la propria).
    pub async fn desk(&self, me: &User, org: &str) -> Result<Desk> {
        if me.rank == Rank::Member {
            return Err("serve un amministratore".into());
        }
        let home = self.home().await?;
        let owner = self.owns(me, &home);
        let companies = if owner { self.companies(&home).await? } else { Vec::new() };
        let org = companies.iter().find(|c| c.id == org).map_or(&me.org, |c| &c.id).clone();
        let people = self.people(me, &org, None).await?;
        Ok(Desk { owner, org, companies, people })
    }
}

/// L'elenco tiene già conto di quello che si è appena fatto.
pub fn shows(d: &Desk, act: &Act) -> bool {
    let find = |id: &str| d.people.iter().find(|p| p.id == id);
    match act {
        Act::List { .. } | Act::Invite { .. } => true,
        Act::AddPerson { email, admin, .. } => {
            let mut all = d.people.iter().filter(|p| p.email.eq_ignore_ascii_case(email.trim()));
            all.any(|p| p.admin == *admin && p.enters)
        }
        Act::SetAdmin { user, on, .. } => find(user).is_some_and(|p| p.admin == *on),
        Act::Active { user, on, .. } => find(user).is_some_and(|p| p.active == *on),
        Act::Remove { user, .. } => find(user).is_none(),
        Act::AddCompany { name } => d.companies.iter().any(|c| c.name == name.trim()),
        Act::RemoveCompany { org, .. } => !d.companies.iter().any(|c| c.id == *org),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l_elenco_di_prima_non_basta() {
        let gina = Member {
            id: "g".into(),
            name: "Gina".into(),
            email: "gina@example.com".into(),
            admin: false,
            enters: true,
            active: true,
            waiting: false,
            locked: false,
        };
        let d = Desk { people: vec![gina], ..Desk::default() };
        let (org, user) = (String::new, || "g".to_string());
        assert!(shows(&d, &Act::List { org: org() }));
        assert!(!shows(&d, &Act::Active { org: org(), user: user(), on: false }));
        assert!(shows(&d, &Act::Active { org: org(), user: user(), on: true }));
        assert!(!shows(&d, &Act::SetAdmin { org: org(), user: user(), on: true }));
        assert!(!shows(&d, &Act::Remove { org: org(), user: user(), confirm: org() }));
        assert!(!shows(&d, &Act::AddCompany { name: "Terza".into() }));
    }
}
