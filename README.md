# Condivisione schermo

Trasmetti il tuo schermo a chi vuoi, dall'app o dal browser. Tutto in Rust: Windows, macOS, Linux e WebAssembly.

```sh
sh scripts/web.sh      # la pagina web, inclusa poi nell'app (facoltativo)
cargo run --release    # l'app
```

Scegli cosa mostrare e come comprimerlo, premi **Inizia a trasmettere** e manda il link: chi guarda lo apre nel browser o nell'app. Per guardare fuori dalla rete locale serve un [server](docs/server.md).

## In team

Al primo avvio l'app chiede l'indirizzo del server e il provider di accesso: Zitadel o qualsiasi altro OIDC. Si accede una volta. Da lì, quando un collega trasmette, il suo schermo si apre da solo sul tuo e senti la sua voce, senza link né PIN. Decidi tu se per tutti, solo per i preferiti o per nessuno.

- **Il tuo microfono è chiuso** finché non lo apri tu. Gli altri possono solo invitarti a parlare. Quando è aperto, una barra rossa lo dice sempre.
- **Mouse e tastiera** si prestano solo rispondendo sì a chi li chiede, anche a più persone insieme, e si riprendono con un clic. Ognuno muove il suo puntatore; il mouse vero va a chi clicca, e nessuno interrompe un trascinamento altrui.
- Più schermi insieme, schermi per alcuni soltanto, puntatori col nome, frecce e cerchi di chi guarda.
- **Link aperto a tutti**: mentre trasmetti puoi crearne uno per chi non ha un account. Chi lo apre guarda e basta; spegnendolo smette subito di valere.
- Attivando l'attesa a finestra chiusa resta solo un'icona: collegato e in attesa, sul nostro Linux di prova, usa 0 ms di CPU in un minuto e circa 3 MB di memoria propria (20 MB contando il programma e le librerie). Si rifà con `scripts/idle.py`.

## Chat, chiamate e riunioni

- **Chat** con una persona o con tutto il team: emoji, reazioni, file fino a 100 MB, "arrivato" e "letto". I messaggi restano solo sui vostri computer. Il server li tiene in coda finché ogni computer non li ha ricevuti, al massimo 30 giorni; i file al massimo 7.
- **Chiamate** a una persona, che squillano, o a tutto il team. Lo schermo mostrato in chiamata lo vede solo chi c'è.
- **Calendario**: riunioni con data, invitati e link. Dal link si entra dal browser senza account, ma solo quando la riunione è iniziata. Gli inviti partono per posta con l'allegato per Outlook, Google e Apple.
- **Notifiche** del sistema anche a finestra chiusa, se è attiva l'attesa. "Non disturbare" le spegne.

Dal browser ci sono chat, file fino a 20 MB, chiamate e riunioni già in calendario. Restano solo gli ultimi 300 messaggi, che si cancellano uscendo dal team.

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

## In due, senza server in mezzo

Se guarda una persona sola, dall'app, il video va da un computer all'altro. Si provano insieme rete locale, Tailscale, IPv6, porta aperta dal router (UPnP o NAT-PMP) e hole punching, e vince la strada più veloce. È cifrato tra i due computer. Se nessuna strada passa, o arriva una terza persona, si usa il server senza interruzioni.

| Provato con reti simulate | Esito |
|---|---|
| Due router normali | diretto in 0,5 s |
| Uno dei due cambia porta ogni volta | diretto in 2-4 s |
| Tutti e due così, uno con UPnP o NAT-PMP | diretto in 0,5 s |
| Tutti e due così | server |
| UDP vietato | server |
| Tailscale vero | diretto in 0,3 s |

Con Tailscale si può fare anche senza alcun server: l'app mostra il link da usare nella vostra rete.

Su Linux servono `libpipewire-0.3-dev libdbus-1-dev libclang-dev libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libegl-dev libgbm-dev libasound2-dev cmake nasm`.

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

"–" vuol dire che non l'abbiamo trovato nelle loro pagine, non che manchi di sicuro. Tuple ha in più la cifratura da un capo all'altro, che qui non c'è.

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
- L'audio del computer è provato con PulseAudio; su macOS serve la versione 14.6 o successiva. La webcam è provata solo con una finta. Trasmettendo dal browser non ci sono né audio del computer né webcam.
- Mentre un collega parla l'audio del computer tace, o si sentirebbe da solo.
- Quando si passa dal server, lui vede le immagini. Voce, messaggi e file passano sempre di lì, e non sono cifrati da un capo all'altro.
- Senza RabbitMQ i messaggi non ancora consegnati si perdono se il server si riavvia. L'app rimanda da sola quelli diretti a una persona, non quelli al team.
- Le riunioni non si ripetono da sole. Dal browser non si registra e non si trascrive.
- Gli inviti sono provati con un server di posta finto, le notifiche non sono provate su Windows e macOS.
- Dal browser si guarda, si parla e si comanda, ma un browser non può farsi comandare.
- I puntatori degli altri si vedono nella finestra dell'app, non sopra al desktop.
- Chi ha il controllo del tuo computer può usare tutto tranne la finestra di quest'app da cui trasmetti: concedilo a chi ti fidi.
- Su Wayland il puntatore non si vede.
- H.264 nel browser richiede HTTPS; in rete locale usa Riquadri.
- In rete locale il collegamento non è cifrato: per cose riservate usa un server con HTTPS.

## Com'è fatto

`crates/video` codec e protocollo · `crates/relay` server, usato anche dentro l'app · `crates/web` pagina WebAssembly · `crates/fakeoidc` Zitadel finto per le prove · `src` app desktop

```sh
cargo test --workspace --exclude web                          # tutto tranne il browser
xvfb-run cargo test --test capture -- --ignored               # cattura vera
sudo tests/rete/nat.sh <cartella>                             # router simulati; tailscale.sh per Tailscale, audio.sh per l'audio
cargo build --release -p relay -p fakeoidc --bins --features relay/native && node crates/web/e2e/e2e.mjs
```
