# Rustrovo

Chat, chiamate, riunioni e schermi condivisi, sul tuo server. Dall'app o dal browser, con la stessa interfaccia. Tutto in Rust: Windows, macOS, Linux e WebAssembly.

```sh
sh scripts/web.sh      # la pagina web, inclusa poi nell'app (facoltativo)
cargo run --release    # l'app
```

Scegli cosa mostrare e come comprimerlo, premi **Inizia a trasmettere** e manda il link: chi guarda lo apre nel browser o nell'app. Per guardare fuori dalla rete locale serve un [server](docs/server.md).

## In team

Al primo avvio l'app chiede l'indirizzo del server e il provider di accesso: Zitadel o qualsiasi altro OIDC. Si accede una volta. Da lì, quando un collega trasmette, il suo schermo si apre da solo sul tuo, senza link né PIN: di base in una finestra piccola e muta. Decidi tu se piccola, a schermo intero, con un avviso da cliccare o niente, anche room per room.

- **Il tuo microfono è chiuso** finché non lo apri tu. Gli altri possono solo invitarti a parlare. Quando è aperto, una barra rossa lo dice sempre.
- **Mouse e tastiera** si prestano solo rispondendo sì a chi li chiede, anche a più persone insieme, e si riprendono con un clic. Ognuno muove il suo puntatore; il mouse vero va a chi clicca, e nessuno interrompe un trascinamento altrui.
- Più schermi insieme, schermi per alcuni soltanto, puntatori col nome, frecce e cerchi di chi guarda.
- **Room**: gruppi con chat, chiamata e schermi. Quelle fisse sono solo del team; quelle temporanee hanno un codice e un link, anche per chi non ha un account, che entra da solo o quando lo accettate. Gli ospiti parlano e vedono gli schermi, non leggono la chat.
- **Trasmetti con un clic** dall'icona, con l'ultimo schermo usato. L'icona diventa rossa finché trasmetti.
- **Link aperto a tutti**: mentre trasmetti puoi crearne uno per chi non ha un account. Chi lo apre guarda e basta; spegnendolo smette subito di valere.
- **Più server insieme**: chi lavora con più aziende entra in ognuna col suo accesso. Una finestra e un'icona sole, un elenco di chat col nome del server accanto. Se uno cade gli altri vanno avanti, e niente passa da uno all'altro.
- **Più dispositivi**: in chiamata ci si può essere da computer e browser insieme, un riquadro per ognuno; il secondo entra muto. Un computer perso si scollega da "I miei dispositivi".
- Attivando l'attesa a finestra chiusa resta solo un'icona: collegato e in attesa usa al massimo 10 ms di CPU al minuto e circa 25 MB di memoria, misurati su Linux e Windows. Si rifà con `scripts/idle.py`.

## Chat, chiamate e riunioni

- **Chat** con una persona, una room o tutto il team: risposte, menzioni, reazioni, correzioni, messaggi fissati, sondaggi, file fino a 100 MB. Sotto un messaggio si può aprire una conversazione a parte, che non si mescola alle altre. Di base i messaggi restano solo sui vostri computer; il server li tiene in coda finché ogni computer non li ha ricevuti, al massimo 30 giorni, e i file al massimo 7.
- **In ordine**: in ogni chat le attività, con chi le fa ed entro quando, e i file raccolti insieme. Le chat si mettono in cartelle, i messaggi si salvano per ritrovarli, le bozze restano. Nell'app le chat si vedono subito, anche se il server non risponde.
- **Cronologia sul server**, se chi lo gestisce la permette: ognuno la accende per tutte le chat o solo per alcune, e la ritrova dal browser o da un altro computer.
- **Cifratura completa**, allo stesso modo: basta che la accenda uno e quella chat è cifrata per tutti e due. Per leggerla altrove serve il codice di recupero, che conosci solo tu.
- **Chiamate** a una persona, che squillano, o a tutto il team, con la mano alzata. Lo schermo mostrato in chiamata lo vede solo chi c'è. Rumore, eco e volume del microfono si regolano nelle impostazioni.
- **Calendario**: riunioni con data, invitati e link, anche ogni giorno, settimana o mese. Dal link si entra dal browser senza account, ma solo quando la riunione è iniziata. Gli inviti partono per posta con l'allegato per Outlook, Google e Apple. «Trova un orario libero» propone quando ci siete tutti, senza dire a nessuno gli impegni degli altri.
- **Webcam** di tutti in una griglia, **lavagna** da disegnare insieme e salvare, **stanze separate** in cui dividersi e poi tornare. Microfono e webcam li apri sempre tu, anche quando cambi stanza.
- **Sottotitoli dal vivo** e **faccine** in chiamata. I sottotitoli li scrive il computer di chi li accende dall'app, e gli altri li vedono anche dal browser. In una chiamata diretta non passano dal server.
- **Messaggi vocali**, che l'app sa mettere per iscritto. **Messaggi programmati** e promemoria, che partono anche a computer spento.
- **Organizzazioni**: chi le amministra invita, disattiva ed elimina le persone dalle impostazioni, e la modifica arriva in Zitadel. [Come si attiva](docs/server.md#organizzazioni).
- **Altre aziende**: due aziende, ognuna col suo server, si collegano e le persone si scrivono, si chiamano, si mostrano lo schermo e hanno room in comune. Serve il sì di tutte e due, e chi riceve accetta o blocca. [Come si attiva](docs/server.md#altre-aziende).
- **Ctrl+K** cerca persone, room, messaggi e sezioni. In chiamata valgono i tasti di Google Meet: **Ctrl+D** microfono, **Ctrl+E** webcam. **Ctrl+/** li elenca tutti.
- **Notifiche** anche a finestra chiusa: nell'app se è attiva l'attesa, nel browser accendendole. Scegli tu cosa mostrano: di base il testo, tranne nelle chat cifrate. Se sei davanti a un dispositivo gli altri non suonano, e "Non disturbare" le spegne tutte.
- **Dal browser** quasi tutto quello che fa l'app: si trasmette con audio e webcam, si disegnano frecce e cerchi, e lo schermo di un collega può restare in una finestrella sopra le altre. La pagina si installa su telefono e computer. Su iPhone le notifiche arrivano solo dopo averla aggiunta alla schermata Home.

Dal browser si manda lo stesso che dall'app, fino al limite del server. Quello che resta nel browser si cancella uscendo dal team.

## Registrazione e trascrizione

**Registra** salva sul tuo computer lo schermo con le voci di tutti, solo il video o solo l'audio. Gli altri vedono sempre chi sta registrando.

La trascrizione la fa il tuo computer: riconosce la lingua, sa chi parla e scrive testo e sottotitoli accanto al video. Il modello si scarica una volta da Hugging Face; l'audio non esce da qui.

| Modello | Peso | Parole sbagliate | In italiano | Tempo rispetto al parlato | Memoria |
|---|---|---|---|---|---|
| **Consigliato** (Parakeet Ultra) | 550 MB | 4,1% | 3,1% | 0,12 | 1,1 GB |
| Tutte le lingue (Whisper small) | 190 MB | 9,3% | 11,0% | 0,64 | 350 MB |
| Leggero (Whisper base) | 60 MB | 18,6% | 22,5% | 0,18 | 170 MB |
| Preciso (Whisper large-v3-turbo) | 574 MB | 4,2%* | 4,5%* | 2,01 | 700 MB |

Misurato su 4 core, senza scheda video, con 200 frasi lette da persone in italiano, inglese, francese, tedesco e spagnolo ([FLEURS](https://huggingface.co/datasets/google/fleurs)); *solo 30 frasi. Si rifà con `scripts/speech.py`. Il consigliato conosce 25 lingue europee; cinese e arabo li fanno gli altri, e lì non è misurato nessuno. Con Whisper le frasi brevissime costano quanto quelle lunghe.

[Parakeet Ultra](https://huggingface.co/moondream/parakeet-ultra) è di Moondream, da [Parakeet](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) di NVIDIA, [convertito](https://huggingface.co/handy-computer/parakeet-ultra-gguf) da handy-computer: licenza CC BY 4.0.

**Riassumi** ricava dalla trascrizione un riassunto, le decisioni e le cose da fare, sempre sul tuo computer. Il modello ([Qwen3 1.7B](https://huggingface.co/Qwen/Qwen3-1.7B-GGUF), Apache 2.0) pesa 1,8 GB e vuole circa 6 GB di memoria liberi. Su 4 core una riunione breve richiede circa mezzo minuto, una da più di un'ora anche dieci o più. Può sbagliare nomi, date e importi, soprattutto nelle riunioni lunghe: segnala da solo le cifre che nella trascrizione non trova, ma va riletto.

## In due, senza server in mezzo

Se guarda una persona sola, dall'app, il video va da un computer all'altro. Si provano insieme rete locale, Tailscale, IPv6, porta aperta dal router (UPnP o NAT-PMP) e hole punching, e vince la strada più veloce. È cifrato tra i due computer. Se nessuna strada passa, o arriva una terza persona, si usa il server senza interruzioni.

Anche una **chiamata in due** può fare a meno del server: vanno diretti voce, webcam, schermo e file, che così non hanno il limite del server (fino a 2 GB). Parte spenta. La accende chi gestisce la room, o chi ha chiamato, anche a chiamata iniziata e anche con un ospite; gli altri lo vedono scritto, perché in quel caso i due si mostrano l'indirizzo di rete. Se la strada diretta tace per un terzo di secondo si parla anche dal server. Funziona tra app, tra browser (con WebRTC) e tra app e browser. Un file mandato così arriva sul computer che è in chiamata, non sugli altri tuoi dispositivi; nel browser arriva fino a 512 MB, e va scaricato prima di chiudere la pagina.

| Provato con reti simulate | Esito |
|---|---|
| Due router normali | diretto in 0,5 s |
| Uno dei due cambia porta ogni volta | diretto in 2-4 s |
| Tutti e due così, uno con UPnP o NAT-PMP | diretto in 0,5 s |
| Tutti e due così | server |
| UDP vietato | server |
| Tailscale vero | diretto in 0,3 s |
| App e browser, due router normali | diretto in 0,3 s |
| App e browser, uno cambia porta ogni volta | server |

Con Tailscale si può fare anche senza alcun server: l'app mostra il link da usare nella vostra rete.

Su Linux servono `libpipewire-0.3-dev libdbus-1-dev libclang-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libegl-dev libgbm-dev libasound2-dev libfontconfig-dev cmake nasm`.

## Audio e webcam

Prima o durante la trasmissione puoi aggiungere l'audio del computer e la webcam, in un angolo o a tutto schermo. Il microfono resta a parte, chiuso finché non lo apri. Nel browser l'audio parte quando chi guarda preme **Attiva audio**. Pausa e Oscura fermano anche il suono.

Per l'audio è scelto Opus a 96 kbps. Stessa musica sintetica per tutti:

| | Banda | CPU (di un core) | Suono rispetto al rumore |
|---|---|---|---|
| Opus 64 | 68 kbps | 0,8% | 15 dB |
| **Opus 96** | 99 kbps | 0,8% | 19 dB |
| Opus 128 | 131 kbps | 0,9% | 22 dB |
| AAC 96 | 99 kbps | 2,2% | 16 dB |
| MP3 96 | 96 kbps | 1,4% | 19 dB |
| Vorbis 128 | 94 kbps | 1,3% | 22 dB |

Vorbis qui misura meglio a parità di banda, ma non è pensato per il tempo reale e Opus regge i pacchetti persi. Dagli altoparlanti di chi trasmette a quelli di chi guarda passano circa 105 ms sulla stessa macchina. Con 20 ms di scorta in meno se ne guadagnavano pochi e si sentivano buchi. Si rifà con `python3 scripts/audio.py`.

La webcam finta, sopra a uno schermo in cui si scrive, porta Riquadri a 1,6 Mbps e H.264 a meno di 0,1. Con la webcam conviene H.264.

## Quale modulo

A 1280×720 e 30 fps, un solo computer con 4 core senza scheda video:

| Modulo | Per cosa | Testo che scorre | Video in un riquadro | Qualità |
|---|---|---|---|---|
| **Riquadri** | codice, slide, documenti | 0,5 Mbps, 5 ms | 15 Mbps, 9 ms | testo senza perdita |
| **H.264** | video, animazioni | 0,6 Mbps, 10 ms | 0,4 Mbps, 5 ms | testo un po' morbido |
| **H.264 hardware** | come sopra, meno CPU | dipende dalla scheda | | |
| **MJPEG** | massima compatibilità | 46 Mbps, 17 ms | 41 Mbps, 17 ms | |
| **H.264 classico** | la prima versione | 23 Mbps, 16 ms | 16 Mbps, 16 ms | |

I millisecondi sono la compressione di un fotogramma. Rifai le misure con `cargo run --release -p video --bin bench`.

Riquadri manda solo i pezzi di schermo cambiati e riconosce lo scorrimento. AV1 e VP9 via software sono stati provati: nel testo comprimono meglio di x264, ma costano 7-18 ms a fotogramma e perdono comunque nitidezza sul testo colorato.

## Quanto pesa

App vera su Linux, schermo 1600×1000, 4 core senza scheda video:

| | CPU (di un core) |
|---|---|
| In attesa | 0% |
| Trasmette, schermo fermo, finestra ridotta a icona | 1,5% |
| Guarda uno schermo fermo | 0,3% |

L'app usa [GPUI](https://www.gpui.rs), la libreria grafica di Zed. Guardando uno schermo 1280×720 a 30 fps, sulla stessa macchina:

| | CPU prima (egui) | CPU ora | Memoria prima | Memoria ora |
|---|---|---|---|---|
| Si scrive | 46% | 28% | 187 MB | 217 MB |
| Testo che scorre | 126% | 77% | 191 MB | 220 MB |
| Video in un riquadro | 129% | 75% | 190 MB | 221 MB |

Un prototipo con un video a 30 fps, sulle macchine di GitHub senza scheda video dedicata:

| | Fotogrammi al secondo, prima e ora | CPU | Memoria |
|---|---|---|---|
| Windows | 2,5 → 30 | 160% → 60% | 115 → 127 MB |
| Mac | 29 → 27 | 28% → 16% | 139 → 148 MB |

Su Mac quattro video insieme occupano circa il doppio della memoria di prima (133 → 300 MB).

Da quando cambia lo schermo di chi trasmette a quando cambia quello di chi guarda, sulla stessa macchina: 70 ms di mediana, 96 ms al 90%. A 20 fotogrammi al secondo, 50 ms sono il passo della cattura.

## Rispetto agli altri

| | Si apre da solo | Controllo | Disegno | Server proprio |
|---|---|---|---|---|
| Questo | sì | su approvazione, anche in più insieme | sì | sì |
| [Tuple](https://tuple.app/) | – | sì | sì | – |
| [Hopp](https://github.com/gethopp/hopp) | – | sì | – | sì |
| [Drovio](https://www.drovio.com) | – | un cursore a testa | – | – |
| [Slack](https://slack.com/help/articles/4402059015315-Use-huddles-in-Slack) | – | – | sì, app desktop | – |
| [Teams](https://support.microsoft.com/en-us/office/present-content-in-microsoft-teams-meetings-fcc2bf59-aecd-4481-8f99-ce55dd836ce8) | – | su approvazione | [sì](https://support.microsoft.com/en-us/teams/meetings-events/use-annotation-while-sharing-your-screen-in-microsoft-teams) | – |

"–" vuol dire che non l'abbiamo trovato nelle loro pagine, non che manchi di sicuro. Tuple cifra anche le chiamate da un capo all'altro; qui solo la chat.

Le loro app non le abbiamo misurate. Abbiamo però dato le stesse immagini al WebRTC di Chromium, la tecnica delle riunioni nel browser, sullo stesso computer a 1280×720 e 30 fps. Banda e nitidezza (PSNR, più alto è meglio):

| | Si scrive | Testo che scorre | Video in un riquadro |
|---|---|---|---|
| **Riquadri** | 0,04 Mbps, senza perdita | 0,62 Mbps, senza perdita | 14,9 Mbps, 39 dB |
| **H.264** | 0,01 Mbps, 32 dB | 0,61 Mbps, 31 dB | 0,40 Mbps, 33 dB |
| WebRTC VP8 | 0,72 Mbps, 33 dB | 2,83 Mbps, 32 dB | 2,83 Mbps, 34 dB |
| WebRTC VP9 | 0,03 Mbps, 33 dB | 1,80 Mbps, 31 dB | 3,53 Mbps, 34 dB |
| WebRTC H.264 | 0,01 Mbps, 32 dB | 0,65 Mbps, 31 dB | 0,46 Mbps, 32 dB |
| WebRTC AV1 | 0,02 Mbps, 33 dB | 0,81 Mbps, 32 dB | 5,41 Mbps, 34 dB |

Sul testo Riquadri è l'unico senza perdita, con banda pari o minore quando scorre. Sui video conviene H.264, che va come quello di WebRTC. Un'app di riunioni può regolare WebRTC in modo diverso. Si rifà con `node scripts/webrtc.mjs`.

## Limiti noti

- Provato dal vivo solo su Linux e nel browser. Su Windows e macOS la CI prova test e cattura dello schermo; voce, icona e controllo remoto vanno provati su macchine vere.
- L'accesso è provato con Zitadel 4.23. Gli altri provider seguono lo stesso standard ma non sono provati; quelli che per le app desktop vogliono un segreto, come Google, non funzionano.
- L'audio del computer è provato con PulseAudio; su macOS serve la versione 14.6 o successiva. La webcam è provata solo con una finta. Dal browser l'audio c'è se il browser permette di condividerlo: di solito Chrome ed Edge, su Windows anche per tutto lo schermo.
- Mentre un collega parla l'audio del computer tace, o si sentirebbe da solo.
- Quando si passa dal server, lui vede le immagini. La voce passa sempre di lì. Messaggi e file li può leggere, se la chat non è cifrata.
- La cifratura delle chat l'abbiamo controllata noi, non esperti esterni. Se qualcuno ruba il codice di recupero legge anche i messaggi vecchi, e una chiave sostituita vale ancora per quelli di prima. Il server vede comunque chi scrive a chi, quando, quanto pesa, e può eliminare o ritardare un messaggio.
- La prima chiave di una persona si prende per buona: per essere sicuri confrontate le cifre a voce. Se cambia, l'app si ferma e lo dice; se in una room cifrata entra qualcuno, pure.
- File aperti e trascrizioni restano in chiaro sul tuo computer. Le chiamate, il controllo remoto e il collegamento diretto si fidano del server: chi lo gestisce potrebbe mettersi in mezzo.
- Dal browser bisogna fidarsi del server, che manda la pagina: per cose riservate usa l'app.
- Senza RabbitMQ i messaggi non ancora consegnati si perdono se il server si riavvia. L'app rimanda da sola quelli diretti a una persona, non quelli al team.
- Dal browser si registra, ma non si trascrive e non si riassume. Chi lo usa sceglie microfono e webcam e può sfocare lo sfondo; il conto lo fa la pagina, con [MediaPipe](https://huggingface.co/onnx-community/mediapipe_selfie_segmentation_landscape) di Google (licenza Apache 2.0). I vocali si sentono solo nei browser che leggono Ogg Opus.
- Le webcam arrivano a 360p e passano dal server; in tanti diventano più piccole. Al massimo 16 accese insieme.
- I messaggi programmati di una chat non cifrata il server può leggerli finché non partono.
- Gli inviti sono provati con un server di posta finto, le notifiche non sono provate su Windows e macOS.
- Dal browser si guarda, si parla e si comanda, ma un browser non può farsi comandare.
- I puntatori degli altri si vedono nella finestra dell'app, non sopra al desktop.
- Chi ha il controllo del tuo computer può usare tutto tranne la finestra di quest'app da cui trasmetti: concedilo a chi ti fidi.
- Su Wayland il puntatore non si vede.
- H.264 nel browser richiede HTTPS; in rete locale usa Riquadri.
- In rete locale il collegamento non è cifrato: per cose riservate usa un server con HTTPS.

## Com'è fatto

`crates/video` codec e protocollo · `crates/relay` server, usato anche dentro l'app · `crates/seal` chat e cifratura, comuni ad app e browser · `crates/web` pagina WebAssembly · `crates/fakeoidc` Zitadel finto per le prove · `src` app desktop

```sh
cargo test --workspace --exclude web                          # tutto tranne il browser
xvfb-run cargo test --test capture -- --ignored               # cattura vera
sudo tests/rete/nat.sh <cartella>                             # router simulati; tailscale.sh per Tailscale, audio.sh per l'audio
cargo build --release -p relay -p fakeoidc --bins --features relay/native && node crates/web/e2e/e2e.mjs
```
