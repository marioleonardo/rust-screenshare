# Un server per tanti spettatori

**In breve:** il relay non ricomprime nulla, quindi il limite è quasi sempre la banda in uscita, non la CPU. Conviene un server dedicato con traffico incluso; quando non basta si aggiungono relay in cascata.

## Quanti spettatori

`spettatori ≈ banda in uscita × 0,7 ÷ Mbps della trasmissione`

| Trasmissione | Mbps | 1 Gbit/s | 10 Gbit/s |
|---|---|---|---|
| Codice o slide (Riquadri) | 0,5 | 1.400 | 14.000 |
| Video (H.264) | 4 | 175 | 1.750 |
| Video pieno con Riquadri | 15 | 45 | 460 |

La scelta del modulo conta più del server: da 15 a 0,5 Mbps gli spettatori diventano 30 volte tanti.

Misure nostre, su 4 core condivisi con il generatore di carico e senza TLS, 30 fps, nessun errore:

| Spettatori | Mbps l'uno | Totale | Ritardo p50 / p99 | Memoria |
|---|---|---|---|---|
| 200 | 2 | 0,4 Gbit/s | – / 9 ms | 9 MB |
| 1.000 | 2 | 2 Gbit/s | 14 / 40 ms | 164 MB |
| 3.000 | 0,2 | 0,6 Gbit/s | 34 / 82 ms | 417 MB |

Con metà dei 200 spettatori a 1 Mbps su una trasmissione da 2, chi ha la rete buona non se ne accorge (p99 7 ms). Chi è lento vede circa 11 fotogrammi al secondo, in ritardo di 0,7 secondi.

Con una rete simulata che perde pacchetti, 50 spettatori e 30 fps sempre pieni:

| Ritardo aggiunto per tratta | Pacchetti persi | Ritardo p50 / p99 |
|---|---|---|
| 20 ms | 1% | 41 / 119 ms |
| 40 ms | 3% | 87 / 283 ms |

Sono su loopback: con una rete vera e TLS vanno rifatte (`loadtest`, sotto) prima di fidarsi. Per confronto, LiveKit dichiara [3.000 spettatori a 720p su 16 core](https://docs.livekit.io/transport/self-hosting/benchmark/) e mediasoup circa [500 flussi per core](https://mediasoup.org/documentation/v3/scalability/).

## Quale server

1. **Fino a 1.000 spettatori leggeri:** un dedicato da 1 Gbit/s, 4-8 core, 8 GB.
2. **Oltre, o video pesante:** un dedicato da 10 Gbit/s, 8+ core veloci.
3. **Tante migliaia o più continenti:** un relay principale che riceve, e relay `UPSTREAM` vicini a chi guarda. Il principale manda una copia per relay e per stanza, non una per spettatore.

I cloud che fanno pagare il traffico in uscita sono la scelta peggiore: 1.000 persone a 2 Mbps per un'ora sono circa 900 GB. Vedi i prezzi di [AWS](https://aws.amazon.com/ec2/pricing/on-demand/) e il traffico incluso dei [dedicati Hetzner](https://docs.hetzner.com/robot/general/traffic/).

## Avvio

```sh
DOMAIN=schermo.esempio.it PUBLISH_KEY=una-chiave-lunga docker compose -f deploy/compose.yml up -d
```

Serve HTTPS: senza, i browser non permettono né di trasmettere né di decodificare H.264.

| Variabile | A cosa serve |
|---|---|
| `PUBLISH_KEY` | Chiave per trasmettere. Senza, può farlo chiunque. |
| `MAX_VIEWERS`, `MAX_ROOMS` | Limiti, per restare dentro la banda. |
| `UPSTREAM` | Relay da cui prendere le stanze (`wss://…`). |
| `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `OIDC_WEB_CLIENT_ID` | Attivano il team, vedi sotto. |
| `OIDC_ROLE` | Facoltativo: entra solo chi ha questo ruolo nel progetto. |
| `ZITADEL_TOKEN` o `ZITADEL_TOKEN_FILE`, `ZITADEL_PROJECT` | Gestire le persone dall'app, vedi [Organizzazioni](#organizzazioni). |
| `OIDC_TEAM_CLAIM`, `OIDC_ROLE_CLAIM`, `OIDC_SCOPES` | Solo per provider diversi da Zitadel, vedi sotto. |
| `DIRECT`, `STUN` | Collegamento diretto quando si è in due, vedi sotto. |
| `DATA` | Cartella per riunioni e file di passaggio. Senza, si perdono al riavvio. |
| `APPS` | Cartella con l'app da far scaricare, di base `app` dentro `DATA`. |
| `AMQP_URL` | Facoltativo: RabbitMQ per i messaggi in attesa. Senza, stanno in memoria. |
| `SMTP_URL`, `SMTP_FROM`, `PUBLIC_URL` | Inviti per posta, vedi sotto. |
| `MAX_FILE_MB` | Peso massimo di un file nella chat, di base 100. |
| `HISTORY` | Cronologia sul server: `off` (di base), `choice` la accende chi vuole, `on` per tutti. |
| `HISTORY_DAYS` | Quanti giorni resta, di base 90. |
| `ENCRYPTION` | Cifratura completa delle chat: `off` (di base), `choice` o `on`. |
| `GUESTS` | `on` permette di entrare nelle riunioni dal link, senza account. Di base `off`. |
| `FEDERATION` | `on` permette di collegarsi ai server di altre aziende, vedi [sotto](#altre-aziende). Di base `off`. Vuole `PUBLIC_URL` e `DATA`. |
| `FEDERATION_PRIVATE` | Solo per prove: accetta anche indirizzi interni e `http://`. |
| `S3_ENDPOINT`, `S3_BUCKET`, `S3_ACCESS_KEY`, `S3_SECRET_KEY`, `S3_REGION` | Cronologia su un archivio S3, vedi sotto. |
| `TRUST_PROXY` | `on` solo dietro un proxy: legge l'IP vero degli spettatori. |
| `TLS_CERT`, `TLS_KEY` | HTTPS senza proxy davanti, vedi sotto. |
| `LISTEN` | Indirizzo, di base `0.0.0.0:7878`. |

**Solo per la propria tailnet**, senza dominio né Docker, basta il [certificato di Tailscale](https://tailscale.com/kb/1153/enabling-https):

```sh
tailscale cert --cert-file relay.crt --key-file relay.key nome.tailnet.ts.net
TLS_CERT=relay.crt TLS_KEY=relay.key PUBLISH_KEY=una-chiave-lunga relay
```

Si apre `https://nome.tailnet.ts.net:7878`; in `http://` non risponde più. Il certificato dura 90 giorni: rilancia il primo comando ogni tanto, il relay lo rilegge da solo.

Sul sistema, per molte connessioni:

```
net.core.somaxconn = 4096
net.core.default_qdisc = fq
net.ipv4.tcp_congestion_control = bbr
```

Le code per chi ha una rete lenta le tiene corte il server da sé. Se davanti c'è un proxy, i suoi buffer si aggiungono. Sopra qualche Gbit/s il primo a cedere è il TLS del proxy: a quel punto più relay dietro un bilanciatore, con gli spettatori divisi tra loro.

Da tenere d'occhio, su `/metrics` (solo interno): `relay_viewers`, `relay_bytes_out`, `relay_frames_skipped`. Se i salti crescono per tutti insieme, la banda è finita.

### Una porta sola, anche dietro IIS

Se non si possono aprire altre porte basta quella del sito: video, voce e chat passano tutti da WebSocket. Si perde solo il collegamento diretto tra due computer.

```sh
PUBLISH_KEY=una-chiave-lunga docker compose -f deploy/prova.yml up -d
```

Senza Docker: `DIRECT=off TRUST_PROXY=on PUBLISH_KEY=una-chiave-lunga relay`.

Su IIS, che deve già avere il sito in HTTPS:

1. Installa la funzionalità **Protocollo WebSocket** di Windows, poi [URL Rewrite](https://www.iis.net/downloads/microsoft/url-rewrite) e [Application Request Routing](https://www.iis.net/downloads/microsoft/application-request-routing).
2. In Application Request Routing, **Server Proxy Settings**, spunta **Enable proxy**.
3. Crea un sito vuoto con il suo indirizzo, metti nella cartella [`deploy/iis/web.config`](../deploy/iis/web.config) e scrivici l'indirizzo del server al posto di `127.0.0.1:7878`.
4. Apri `https://indirizzo-del-sito/health`: deve rispondere `ok`.

La porta 7878 deve essere raggiungibile solo da IIS, o qualcuno potrebbe fingere di avere un altro indirizzo.

Prova di carico, mentre qualcuno trasmette o da sola:

```sh
cargo run --release -p relay --bin loadtest -- indirizzo:7878 1000 30 30 500
```

## Altre aziende

Ogni azienda ha il suo server, e le persone di due aziende possono scriversi e chiamarsi restando ognuna a casa propria. Accessi e token non escono mai: i due server si parlano firmando ogni richiesta con la loro chiave.

1. Tutte e due accendono `FEDERATION=on`, con `PUBLIC_URL` in https.
2. Chi amministra apre **Impostazioni, Altre aziende** e aggiunge l'indirizzo dell'altra. Finché non l'hanno fatto tutte e due non succede niente.
3. Confrontate a voce i due codici: se sono gli stessi, nessuno è in mezzo.

Lì si sceglie anche chi può parlare con l'esterno, e cosa: file, chiamate e schermi, room in comune, controllo di un vostro computer (spento finché non lo accendete). Una persona di fuori si trova solo col suo indirizzo completo (`nome.cognome@chat.example.com`), e può scrivere al massimo tre messaggi prima di essere accettata. Ognuna delle due aziende può interrompere subito, e se una manda troppo l'altra la rallenta. Se una obbliga la cifratura vale per entrambe, e ogni server tiene la sua copia solo se ha la cronologia accesa.

Una chiamata vive sul server di chi chiama. Chi risponde passa dal suo, che porta voce e schermi da una parte all'altra: serve banda su tutti e due. Se la chiamata diretta è accesa, in due ci si vede l'indirizzo di rete come tra colleghi.

In una room fissa ci può stare anche una seconda azienda. La gestisce chi l'ha creata, che aggiunge solo persone con cui si è già accettato; gli altri si parlano lì dentro, e per scriversi da soli devono cercarsi. Se il collegamento si interrompe, la room resta a chi l'ha creata, senza gli altri.

La chiave è `federation.key`, dentro `DATA`: è nella copia, e se si perde le altre aziende devono aggiungervi di nuovo. Su un server la usa una sola organizzazione.

Prima di scambiare dati personali con un'altra azienda sentite chi segue la vostra parte legale: queste sono solo informazioni, non un parere.

## Copia, ripristino, aggiornamento

Tutto quello che conta sta nel volume `relay`: gruppi, riunioni, cronologia, registro. Se la cronologia è su S3 o i messaggi in attesa su RabbitMQ, vanno copiati anche quelli. Zitadel ha [la sua guida](https://zitadel.com/docs/self-hosting/manage/production).

**Copia.** Qualche secondo a server fermo, così non manca nulla. Le app aspettano e si ricollegano da sole.

```sh
docker compose -f deploy/compose.yml stop relay
docker run --rm -v deploy_relay:/data:ro -v "$PWD":/copia alpine tar czf /copia/rustrovo.tgz -C /data .
docker compose -f deploy/compose.yml start relay
```

Dentro ci sono le conversazioni: conservala come tale, fuori da questo server. Ogni tanto prova a ripristinarla su un server di prova.

**Ripristino**, anche su un server nuovo e con lo stesso `.env`:

```sh
docker compose -f deploy/compose.yml stop relay
docker run --rm -v deploy_relay:/data -v "$PWD":/copia alpine sh -c "rm -rf /data/* && tar xzf /copia/rustrovo.tgz -C /data"
docker compose -f deploy/compose.yml up -d
```

**Aggiornamento.** Prima la copia, poi il server, poi le app: il server nuovo parla con le app della versione prima.

```sh
git fetch --tags && git checkout v0.4.0
docker compose -f deploy/compose.yml up -d --build
```

Se qualcosa non va, torna alla versione di prima e ripristina la copia.

**L'app dal proprio server.** Metti in una cartella i file della release, compresi `SHA256SUMS` e `versione.txt`, e copiala. Si scaricano da `/app`, e chi ha una versione più vecchia riceve un avviso.

```sh
docker compose -f deploy/compose.yml cp cartella/. relay:/data/app
```

Prima controlla le impronte: `cd cartella && sha256sum -c SHA256SUMS`.

## Il team con Zitadel

Nella console di Zitadel, in un progetto, due applicazioni con PKCE e senza segreto:

1. **Native**, per l'app desktop. Redirect `http://127.0.0.1/callback`. Il suo id va in `OIDC_CLIENT_ID`.
2. **User Agent**, per il browser. Redirect `https://schermo.esempio.it/`. Il suo id va in `OIDC_WEB_CLIENT_ID`.

In tutte e due attiva **Refresh Token**, altrimenti l'accesso va rifatto ogni volta. In `OIDC_ISSUER` va l'indirizzo di Zitadel, con `https://`.

Chi sta nella stessa organizzazione è nello stesso team; le altre organizzazioni non si vedono. Nomi e ruoli arrivano dai [claim](https://zitadel.com/docs/apis/openidoauth/claims) e dagli [scope](https://zitadel.com/docs/apis/openidoauth/scopes) di Zitadel. Chi viene disattivato perde tutto, anche il video che sta guardando o trasmettendo, entro 12 minuti circa.

### Organizzazioni

Facoltativo: chi amministra gestisce le persone da Impostazioni, Organizzazione, senza aprire Zitadel.

1. Nel progetto crea i ruoli `admin` e `owner`. Il primo gestisce la propria organizzazione; il secondo crea ed elimina anche le altre, e vale solo in quella che possiede il progetto.
2. Dai `owner` alla prima persona, dalla console di Zitadel. Le altre poi si nominano dall'app. Se condividi a mano il progetto con un'altra organizzazione, non includere `owner`.
3. Crea un account di servizio con i soli incarichi `IAM_ORG_MANAGER` e `IAM_USER_MANAGER`, e un suo token. Non serve quello di chi amministra tutto Zitadel.
4. Metti il token in un file leggibile solo dal server e indicalo in `ZITADEL_TOKEN_FILE`; in `ZITADEL_PROJECT` va l'id del progetto.

Il token resta sul server: app e browser non lo vedono mai. Gli inviti li manda Zitadel, che deve avere la posta configurata. Per eliminare bisogna riscrivere il nome; chi ha incarichi in Zitadel da qui non si tocca. Ogni modifica finisce in `registro.log`, nella cartella `DATA`, con i soli identificativi.

I ruoli possono avere altri nomi: `OIDC_ADMIN_ROLE` e `OIDC_OWNER_ROLE`.

**Con un altro provider OIDC** servono le stesse due applicazioni, senza segreto e con refresh token. In più:

- `OIDC_TEAM_CLAIM`: il campo che dice di che team è una persona. Con `*` tutti quelli che riescono ad accedere vedono tutti: va bene solo per un provider aziendale, mai per uno pubblico.
- `OIDC_ROLE_CLAIM`: dove stanno ruoli o gruppi, per esempio `groups`. Il campo deve arrivare da `userinfo`.
- `OIDC_SCOPES`: di solito `openid profile offline_access`.

**Messaggi e riunioni.** Il server tiene i messaggi solo finché ogni computer non li ha presi. Con `AMQP_URL` (`amqp://…`, o `amqps://…` fuori dalla rete interna) sopravvivono a un riavvio. Per gli inviti serve un server di posta: `SMTP_URL` è del tipo `smtps://utente:password@posta.esempio.it`, con i caratteri speciali della password scritti come negli indirizzi web, `SMTP_FROM` è il mittente e `PUBLIC_URL` l'indirizzo di questo server, che finisce nel link.

**Cronologia.** Sta nella cartella `DATA`, o su un archivio compatibile con S3 come [RustFS](https://rustfs.com), se c'è `S3_ENDPOINT`. Il bucket va creato prima. I messaggi delle chat cifrate ci finiscono cifrati. Chi scrive in una chat conservata lo vede scritto in alto. Il server può anche avvisare per posta chi non legge un messaggio, se ha `SMTP_URL` e la persona lo accende: l'avviso dice solo chi ha scritto.

**Notifiche nel browser.** Arrivano anche a pagina chiusa passando dal servizio del browser (Google, Apple, Mozilla o Microsoft): il server deve poterlo raggiungere in uscita, porta 443. Il contenuto è cifrato e il servizio non lo legge; vede solo che è arrivato un avviso. La chiave sta in `DATA/push.key`: senza `DATA` cambia a ogni riavvio, e fino a quando non si riapre la pagina gli avvisi non arrivano.

**In due senza passare dal server.** Quando guarda una sola persona dall'app, il server fa incontrare i due computer e il video va diretto; se arriva un terzo si torna sul server, senza interruzioni. Voce, puntatori e permessi passano sempre di qui.

Bisogna aprire in UDP la porta del server e quella dopo (7878 e 7879): servono a dire a ognuno con che indirizzo si vede da fuori. In alternativa `STUN=host:porta,host:porta`. `DIRECT=off` spegne tutto, anche verso altre aziende, per esempio se le persone non devono conoscere l'indirizzo l'una dell'altra.

Il team vive nella memoria di un solo server: i relay in cascata servono per gli spettatori, non per l'accesso.

## Perché WebSocket e non WebRTC

WebSocket passa da ogni proxy, è semplice e in Rust sta in poche centinaia di righe. Il prezzo: su reti che perdono pacchetti TCP si ferma ad aspettare, dove WebRTC o QUIC proseguono. Per schermo e LAN va bene; se servono meno di 200 ms su reti mobili scadenti, il passo successivo è [Media over QUIC](https://doc.moq.dev/bin/relay/), che ha già un relay in Rust con lo stesso schema a cascata.

Prima della produzione: revisione di sicurezza, prova in un ambiente di test e carico realistico.
