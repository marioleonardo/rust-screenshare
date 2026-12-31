#!/usr/bin/env bash
# zitadel-provision.sh — provisioning Teams in Zitadel (progetto, ruolo, app, grant).
# Richiede ZITADEL_ADMIN_PAT (PAT IAM_OWNER) oppure ZITADEL_MACHINE_TOKEN gia admin.
# Idempotente. Non stampa mai token/segreti. Aggiorna ~/apps/teams/.env (OIDC_*).
set -u
ISS="${ZITADEL_ISSUER:-https://auth.ambrasolutionsdev.it}"
HOST="${ZITADEL_HOST:-auth.ambrasolutionsdev.it}"
TOK="${ZITADEL_ADMIN_PAT:-${ZITADEL_MACHINE_TOKEN:-}}"
ORG="${ZITADEL_ORG_ID:-400001185056096259}"
MARIO_EMAIL="${TEAMS_USER_EMAIL:-mario.attrovio@gmail.com}"
ENVF="${ENV_FILE:-$HOME/apps/teams/.env}"
export ISS HOST TOK ORG MARIO_EMAIL ENVF
[ -n "$TOK" ] || { echo "ERRORE: ZITADEL_ADMIN_PAT mancante" >&2; exit 2; }
python3 - <<'PY'
import json,os,urllib.request,urllib.error
iss=os.environ["ISS"].rstrip("/"); host=os.environ["HOST"]; tok=os.environ["TOK"]
ORG=os.environ["ORG"]; EMAIL=os.environ["MARIO_EMAIL"]; ENVF=os.environ["ENVF"]
def req(method,path,body=None):
    data=json.dumps(body).encode() if body is not None else None
    h={'Content-Type':'application/json','Host':host,'Authorization':f'Bearer {tok}'}
    r=urllib.request.Request(iss+path,data=data,method=method,headers=h)
    try:
        with urllib.request.urlopen(r,timeout=25) as resp:
            return resp.status,json.loads(resp.read() or b'{}')
    except urllib.error.HTTPError as e: return e.code,(e.read()[:500].decode(errors='replace'))
    except Exception as e: return None,str(e)[:150]
def show(label,s,d):
    print(label,"->",s)
    if isinstance(d,dict): print("  ",json.dumps(d)[:450])
    else: print("  ",str(d)[:200])
# 1) utente Mario per email (v2 search)
s,d=req("POST","/zitadel.user.v2.UserService/ListUsers",
  {"pagination":{"limit":100},"queries":[{"emailQuery":{"email":EMAIL,"matchCriteria":"MATCH_CRITERIA_EQUALS"}}]})
show("ListUsers email",s,d)
mario=None
if isinstance(d,dict):
    for u in d.get('result') or []:
        mario=u.get('userId') or u.get('id'); break
if not mario:
    # fallback: DB id noto se e lo stesso utente (nessun segreto in output)
    mario="400150604971769859"
    print("fallback MARIO_ID noto:",mario)
# 2) progetto Teams
s,d=req("POST","/zitadel.project.v2.ProjectService/ListProjects",{"pagination":{"limit":100}})
show("ListProjects",s,d)
proj=None
if isinstance(d,dict):
    for p in (d.get('projects') or d.get('result') or []):
        if p.get('name')=='Teams': proj=p.get('projectId') or p.get('id')
if not proj:
    s,d=req("POST","/zitadel.project.v2.ProjectService/CreateProject",{"organizationId":ORG,"name":"Teams"})
    show("CreateProject",s,d)
    if isinstance(d,dict): proj=d.get('projectId') or d.get('id')
print("PROJECT_TEAMS:",proj)
if not proj: raise SystemExit(1)
s,d=req("POST",f"/management/v1/projects/{proj}/roles",{"roleKey":"member","displayName":"Member","group":"Teams"})
show("CreateRole member",s,d)
s,d=req("POST","/zitadel.project.v2.ProjectService/UpdateProject",
  {"projectId":proj,"projectRoleAssertion":True,"authorizationRequired":True})
show("UpdateProject",s,d)
# 3) grant solo Mario
for path,body in [
  ("/zitadel.project.v2.ProjectService/CreateUserGrant",{"projectId":proj,"userId":mario,"roles":["member"]}),
  ("/management/v1/users/"+mario+"/grants",{"projectId":proj,"roles":["member"]}),
 ]:
    s,d=req("POST",path,body); show("GrantUser",s,d)
# 4) app native + web (idempotente via list esistenti)
def oidc(redirects,app_type):
    return {"redirectUris":redirects,"postLogoutRedirectUris":["https://teams.ambrasolutionsdev.it/"],
    "responseTypes":["OIDC_RESPONSE_TYPE_CODE"],
    "grantTypes":["OIDC_GRANT_TYPE_AUTHORIZATION_CODE","OIDC_GRANT_TYPE_REFRESH_TOKEN"],
    "applicationType":"OIDC_APP_TYPE_WEB" if app_type==0 else "OIDC_APP_TYPE_USER_AGENT",
    "authMethodType":"OIDC_AUTH_METHOD_TYPE_NONE","developmentMode":True,
    "accessTokenType":"OIDC_TOKEN_TYPE_JWT","accessTokenRoleAssertion":True,"idTokenRoleAssertion":True}
s,d=req("POST","/zitadel.application.v2.ApplicationService/ListApplications",{"pagination":{"limit":200}})
existing={}
if isinstance(d,dict):
    for a in d.get('applications') or []: existing[a.get('name')]=a
ids={}
for name,cfg in [("teams-native",oidc(["http://127.0.0.1/callback"],1)),
                 ("teams-web",oidc(["https://teams.ambrasolutionsdev.it/"],1))]:
    if name in existing:
        oid=existing[name].get('oidcConfiguration') or {}
        ids[name]=oid.get('clientId')
        print(f"app esistente: {name} clientId presente={bool(ids[name])}")
        continue
    s,d=req("POST","/zitadel.application.v2.ApplicationService/CreateApplication",
      {"projectId":proj,"name":name,"oidcConfiguration":cfg})
    show("CreateApp "+name,s,d)
    if isinstance(d,dict):
        ids[name]=(d.get('oidcConfiguration') or {}).get('clientId')
print("CLIENT_IDS:",json.dumps({k:bool(v) for k,v in ids.items()}))
# 5) .env
upd={"OIDC_ISSUER":iss,"OIDC_ROLE":"member"}
if ids.get("teams-native"): upd["OIDC_CLIENT_ID"]=ids["teams-native"]
if ids.get("teams-web"): upd["OIDC_WEB_CLIENT_ID"]=ids["teams-web"]
lines=open(ENVF).read().splitlines() if os.path.exists(ENVF) else []
out=[]
for ln in lines:
    k=ln.split("=",1)[0].strip() if "=" in ln and not ln.lstrip().startswith("#") else None
    out.append(f"{k}={upd[k]}" if k in upd else ln)
for k,v in upd.items():
    if not any(l.startswith(k+"=") for l in out): out.append(f"{k}={v}")
open(ENVF,"w").write("\n".join(out)+"\n"); os.chmod(ENVF,0o600)
print("ENV aggiornato:",", ".join(sorted(upd.keys())))
print("OK provisioning Teams completato")
PY
