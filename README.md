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
- **Mouse e tastiera** si prestano solo rispondendo sì a chi li chiede, e si riprendono con un clic.
- Più schermi insieme, schermi per alcuni soltanto, puntatori col nome, frecce e cerchi di chi guarda.
- Attivando l'attesa a finestra chiusa resta solo un'icona: sul nostro Linux di prova 0 ms di CPU in un minuto e circa 3 MB di memoria propria.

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
| Questo | sì | su approvazione | sì | sì |
| [Tuple](https://tuple.app/) | – | sì | sì | – |
| [Hopp](https://github.com/gethopp/hopp) | – | sì | – | sì |
| [Drovio](https://www.drovio.com) | – | un cursore a testa | – | – |
| [Slack](https://slack.com/help/articles/4402059015315-Use-huddles-in-Slack) | – | – | sì, app desktop | – |
| [Teams](https://support.microsoft.com/en-us/office/present-content-in-microsoft-teams-meetings-fcc2bf59-aecd-4481-8f99-ce55dd836ce8) | – | su approvazione | [sì](https://support.microsoft.com/en-us/teams/meetings-events/use-annotation-while-sharing-your-screen-in-microsoft-teams) | – |

"–" vuol dire che non l'abbiamo trovato nelle loro pagine, non che manchi di sicuro. Loro hanno in più cifratura da un capo all'altro (Tuple) e due cursori insieme (Tuple, Drovio): qui non ci sono.

## Limiti noti

- Provato dal vivo solo su Linux e nel browser. Su Windows e macOS la CI prova test e cattura dello schermo; voce, icona e controllo remoto vanno provati su macchine vere.
- L'accesso è provato con Zitadel 4.23. Gli altri provider seguono lo stesso standard ma non sono provati; quelli che per le app desktop vogliono un segreto, come Google, non funzionano.
- Quando si passa dal server, lui vede le immagini. La voce passa sempre di lì.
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
sudo tests/rete/nat.sh <cartella>                             # router simulati; tailscale.sh per Tailscale
cargo build --release -p relay -p fakeoidc --bins --features relay/native && node crates/web/e2e/e2e.mjs
```
