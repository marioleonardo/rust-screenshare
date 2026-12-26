//! Le poche API di Zitadel usate per gestire persone e organizzazioni, in memoria.

use crate::Fake;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::sync::Arc;

pub const TOKEN: &str = "chiave-di-prova";
pub const PROJECT: &str = "progetto";
/// L'organizzazione che possiede il progetto.
pub const HOME: &str = "org-1";

#[derive(Clone, Debug)]
pub struct Person {
    pub id: String,
    pub org: String,
    pub name: String,
    pub email: String,
    pub active: bool,
    pub verified: bool,
    pub roles: Vec<String>,
}

pub struct Store {
    pub orgs: Vec<(String, String)>,
    pub people: Vec<Person>,
    /// Chi ha incarichi dentro Zitadel.
    pub keepers: Vec<String>,
    /// Gli inviti partiti, per persona.
    pub invites: Vec<String>,
    next: u32,
}

impl Default for Store {
    fn default() -> Self {
        let person = |(id, name, org, role): (&str, &str, &str, &str)| Person {
            id: id.into(),
            org: org.into(),
            name: name.into(),
            email: format!("{id}@example.com"),
            active: true,
            verified: true,
            roles: if id == "anna" { vec![role.into(), "owner".into()] } else { vec![role.into()] },
        };
        Store {
            orgs: vec![(HOME.into(), "Squadra org-1".into()), ("org-2".into(), "Squadra org-2".into())],
            people: crate::PEOPLE.into_iter().map(person).collect(),
            keepers: vec!["elena".into()],
            invites: Vec::new(),
            next: 0,
        }
    }
}

impl Store {
    pub fn person(&mut self, id: &str) -> Option<&mut Person> {
        self.people.iter_mut().find(|p| p.id == id)
    }

    fn new_id(&mut self) -> String {
        self.next += 1;
        format!("nuovo-{}", self.next)
    }
}

/// Il valore di un filtro, se c'è.
fn filter<'a>(b: &'a Value, list: &str, path: &str) -> Option<&'a str> {
    b[list].as_array()?.iter().find_map(|f| f.pointer(path)?.as_str())
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|r| r.as_str().map(Into::into)).collect()
}

pub async fn api(
    State(f): State<Arc<Fake>>,
    method: Method,
    Path(path): Path<String>,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    if h.get("authorization").is_none_or(|v| v != &format!("Bearer {TOKEN}")) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut s = f.store.lock().unwrap();
    let parts: Vec<&str> = path.split('/').collect();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let v = match (method.as_str(), &parts[..]) {
        (_, ["zitadel.project.v2.ProjectService", "GetProject"]) => {
            json!({ "project": { "projectId": PROJECT, "organizationId": HOME } })
        }
        (_, ["zitadel.project.v2.ProjectService", "ListProjectGrants"]) => {
            let grants = s.orgs.iter().filter(|o| o.0 != HOME).map(|(id, name)| {
                json!({ "projectId": PROJECT, "grantedOrganizationId": id, "grantedOrganizationName": name })
            });
            json!({ "projectGrants": grants.collect::<Vec<_>>() })
        }
        (_, ["zitadel.project.v2.ProjectService", "CreateProjectGrant"]) => json!({}),
        (_, ["zitadel.internal_permission.v2.InternalPermissionService", "ListAdministrators"]) => {
            json!({ "administrators": s.keepers.iter().map(|k| json!({ "user": { "id": k } })).collect::<Vec<_>>() })
        }
        (_, ["zitadel.authorization.v2.AuthorizationService", "ListAuthorizations"]) => {
            let org = filter(&b, "filters", "/organizationId/id");
            let user = filter(&b, "filters", "/inUserIds/ids/0");
            let fits = |p: &&Person| org.is_none_or(|o| o == p.org) && user.is_none_or(|u| u == p.id);
            let all = s.people.iter().filter(fits).filter(|p| !p.roles.is_empty()).map(|p| {
                json!({
                    "id": format!("permesso-{}", p.id),
                    "project": { "id": PROJECT },
                    "organization": { "id": p.org },
                    "user": { "id": p.id },
                    "roles": p.roles.iter().map(|r| json!({ "key": r })).collect::<Vec<_>>(),
                })
            });
            json!({ "authorizations": all.collect::<Vec<_>>() })
        }
        (_, ["zitadel.authorization.v2.AuthorizationService", what]) => {
            let user = match *what {
                "CreateAuthorization" => text(&b["userId"]),
                _ => text(&b["id"]).trim_start_matches("permesso-").into(),
            };
            let Some(p) = s.person(&user) else { return StatusCode::NOT_FOUND.into_response() };
            p.roles = strings(&b["roleKeys"]);
            json!({ "id": format!("permesso-{user}") })
        }
        (_, ["v2", "organizations", "_search"]) => {
            let id = filter(&b, "queries", "/idQuery/id");
            let all = s.orgs.iter().filter(|o| id.is_none_or(|i| i == o.0));
            json!({ "result": all.map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>() })
        }
        ("POST", ["v2", "organizations"]) => {
            let name = text(&b["name"]);
            if s.orgs.iter().any(|o| o.1 == name) {
                return (StatusCode::CONFLICT, Json(json!({}))).into_response();
            }
            let id = s.new_id();
            s.orgs.push((id.clone(), name));
            json!({ "organizationId": id })
        }
        ("DELETE", ["v2", "organizations", id]) => {
            s.orgs.retain(|o| o.0 != *id);
            s.people.retain(|p| p.org != *id);
            json!({})
        }
        ("POST", ["v2", "users", "new"]) => {
            let email = text(&b["human"]["email"]["email"]);
            if s.people.iter().any(|p| p.email == email) {
                return (StatusCode::CONFLICT, Json(json!({}))).into_response();
            }
            let id = s.new_id();
            let part = |k: &str| text(&b["human"]["profile"][k]);
            s.people.push(Person {
                id: id.clone(),
                org: text(&b["organizationId"]),
                name: format!("{} {}", part("givenName"), part("familyName")),
                email,
                active: true,
                verified: false,
                roles: Vec::new(),
            });
            json!({ "id": id })
        }
        ("POST", ["v2", "users"]) => {
            let org = filter(&b, "queries", "/organizationIdQuery/organizationId");
            let user = filter(&b, "queries", "/inUserIdsQuery/userIds/0");
            let fits = |p: &&Person| org.is_none_or(|o| o == p.org) && user.is_none_or(|u| u == p.id);
            let all = s.people.iter().filter(fits).map(|p| {
                json!({
                    "userId": p.id,
                    "details": { "resourceOwner": p.org },
                    "state": if p.active { "USER_STATE_ACTIVE" } else { "USER_STATE_INACTIVE" },
                    "human": {
                        "profile": { "displayName": p.name },
                        "email": { "email": p.email, "isVerified": p.verified },
                    },
                })
            });
            json!({ "result": all.collect::<Vec<_>>() })
        }
        ("DELETE", ["v2", "users", id]) => {
            s.people.retain(|p| p.id != *id);
            json!({})
        }
        ("POST", ["v2", "users", id, what]) => {
            if *what == "invite_code" {
                s.invites.push(id.to_string());
            } else if let Some(p) = s.person(id) {
                p.active = *what == "reactivate";
            }
            json!({})
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(v).into_response()
}
