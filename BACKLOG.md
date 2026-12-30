# Piano

Uno strumento da usare con più clienti: ogni azienda ha il suo server, ospitato da lei o da noi. Cosa c'è già sta in [TODO.md](TODO.md), quello che per ora non si fa in [IDEE.md](IDEE.md).

| | Parte | Finita quando |
|---|---|---|
| 1 | [GPUI](#1-gpui) | fa tutto quello che fa la 0.3, con misure uguali o migliori |
| 2 | [Basi](#2-basi) | un server si aggiorna e si ripristina senza perdere dati |
| 3 | [Dispositivi e più server](#3-dispositivi-e-più-server) | con tre server collegati ne cade uno e gli altri continuano |
| 4 | [Room](#4-room) | uno trasmette e ognuno vede quello che ha scelto |
| 5 | [Notifiche e web](#5-notifiche-e-web) | arriva una notifica a pagina chiusa |
| 6 | [Chiamata diretta](#6-chiamata-diretta) | se il diretto cade, la chiamata continua dal server |
| 7 | [Il meglio degli altri](#7-il-meglio-degli-altri) | ogni voce c'è in app e web |
| 8 | [Federazione](#8-federazione) | due aziende si parlano e nessuna vede dati in più |
| 9 | [Controllo finale](#9-controllo-finale) | revisione fatta, prove vere superate |

Per ogni parte: PR piccole, prove insieme al codice, CI verde, consumo in attesa rimisurato, versione precedente che funziona ancora.

## 1. GPUI

L'interfaccia dell'app si rifà con [GPUI](https://github.com/zed-industries/gpui), la libreria di Zed e di [Rusty Teams](https://github.com/danieldaeschle/rusty-teams). Il web resta com'è.

1. Prototipo a parte: chat da 10.000 messaggi, un video a schermo intero e quattro insieme, scrittura con emoji e accenti.
2. Confronto con egui: avvio, memoria, CPU, fluidità, ritardo del video. Si resta su egui solo se qualcosa peggiora e non si riesce a risolvere. Riserva: Slint.
3. Tutta l'interfaccia, con le prove. Egui si toglie. Impostazioni e chat della 0.3 si conservano.

La prima release è la 0.4, quando fa tutto quello che fa la 0.3. L'attesa a finestra chiusa non usa l'interfaccia e resta leggera.

## 2. Basi

- App e server di versioni diverse si capiscono. Oggi si rifiutano.
- Avviso quando esce una versione nuova. L'app si scarica dal proprio server.
- Errori in un file, con "Salva diagnosi": senza messaggi, nomi né chiavi.
- Guida per installare, fare la copia di sicurezza, ripristinare e aggiornare.
- Chiave del server nel portachiavi, con "Dimentica".

## 3. Dispositivi e più server

- Ogni dispositivo ha un nome, come `mario-portatile`, che si può cambiare. Sotto resta un codice fisso.
- L'accesso dura a lungo. Da "I miei dispositivi" si scollega un computer perso.
- La stessa persona sta in chiamata con più dispositivi, ognuno col suo riquadro. Si può sentire e parlare anche da più di uno; ogni microfono e altoparlante si accende e spegne con un tocco. Chi entra col secondo parte muto, per non fischiare.
- L'app resta collegata a più server, con un accesso per ognuno: una sola icona, una sola finestra, il nome del server accanto a ogni chat. I dati di un server non passano a un altro.

## 4. Room

Sono i gruppi della chat, con in più la trasmissione. Ci si iscrive a più room insieme.

**Fisse**: le crea chiunque abbia un account, restano salvate, niente ospiti.

**Temporanee**: per un evento, con un codice o un link generato.

- Restano nel tempo e si possono riaprire, come i link di Google Meet. Chi ha un account entra anche prima e dopo l'evento. Dopo un anno senza uso si archiviano.
- Durante l'evento gli ospiti entrano da soli, o quando qualcuno li accetta se la room è impostata così. Fuori orario aspettano.
- Tutti gli invitati con un account aggiungono e gestiscono gli ospiti. Chi ha creato la room può tenerlo solo per sé. Un ospite non invita altri ospiti. Se chi la gestisce non c'è più, passa a un amministratore.
- Il server deve accettare ospiti.

**Quando qualcuno trasmette**: finestra piccola, schermo intero, banner da cliccare o niente; muta o con audio. C'è una regola generale e, entrando, una per ogni room. Di base: finestra piccola e muta. Se trasmettono in più room, una finestra sola a riquadri.

**Trasmettere**: un clic dal menu dell'icona, con l'ultimo schermo usato. L'icona diventa rossa. Mai senza un clic.

In attesa si consuma quasi come oggi: circa 20 MB e CPU quasi a zero, da rimisurare con più server.

## 5. Notifiche e web

- Ognuno sceglie cosa mostrare, in app e web. Di base il testo si vede nelle chat normali e non in quelle cifrate.
- Pagina **installabile** su telefono e computer, con notifiche anche a pagina chiusa.
- [Room](#4-room): iscriversi, entrare con un codice, vedere da sole le trasmissioni a pagina aperta.
- Finestrella sempre in primo piano e schermo intero.
- Trasmettere con audio e webcam, dove il browser lo permette. Frecce e cerchi come nell'app.
- Telefono come [secondo dispositivo](#3-dispositivi-e-più-server), con un QR.
- Registrare sul proprio computer, avvisando tutti.
- Scelta di microfono e webcam, sfondo sfocato, file più grandi di 20 MB.

Restano solo nell'app: farsi comandare, trasmettere dall'icona, trascrizione e riassunto.

## 6. Chiamata diretta

Oggi va diretto solo lo schermo, in due e tra due app.

- In due vanno diretti schermo, voce, webcam e file. Poi anche dal browser, con WebRTC.
- Parte spenta. La imposta chi gestisce la [room](#4-room), fissa o temporanea, anche durante la chiamata e anche con un ospite. Gli altri non la cambiano, ma vedono sempre se si è diretti: in quel caso i due si mostrano l'indirizzo di rete.
- Se entra un terzo, o il diretto cade, si passa dal server senza interrompere.
- Si misurano ritardo, CPU e quante volte riesce.

## 7. Il meglio degli altri

| Cosa | Da chi |
|---|---|
| Conversazioni sotto un messaggio, per non mescolare gli argomenti | Google Chat, Slack, Zulip |
| Attività assegnate e file raccolti in ogni room | Google Chat |
| Trovare un orario libero per tutti | Google Calendar, Teams |
| Sottotitoli dal vivo, fatti dal proprio computer | Google Meet, Teams |
| Reazioni in chiamata | Google Meet, Zoom |
| Chat in cartelle, messaggi salvati, bozze | Slack, Teams |
| Chat salvate sul computer che si vedono subito, scorciatoie da tastiera | Rusty Teams |

Prima di ogni voce si guarda anche come la fanno Mattermost, Rocket.Chat, Element, Nextcloud Talk e Jitsi.

## 8. Federazione

Aziende diverse, ognuna col suo server e il suo accesso, che si parlano come in Teams.

- Ognuno accede solo a casa propria. I server si parlano con chiavi firmate: accessi e token non escono mai.
- Spenta di base. Tutte e due le aziende devono dire sì; ognuna può interrompere subito.
- Chi amministra sceglie chi può parlare con l'esterno e cosa si può fare. Il controllo remoto da esterni parte spento.
- Una persona esterna si cerca solo con l'indirizzo completo. Il primo messaggio si accetta o si blocca. Il nome dell'azienda si vede sempre.
- Valgono le regole normali: in chiaro o cifrata. Se una delle due aziende obbliga la cifratura, vale per entrambe. Ogni server tiene la sua copia, se la cronologia è accesa.

In ordine: chat e presenza, chiamate e schermo, [room](#4-room) condivise. Per i dati personali scambiati tra aziende serve il parere di chi segue la parte legale.

## 9. Controllo finale

- Revisione di sicurezza fatta da noi: cifratura, organizzazioni, ospiti, room, chiamata diretta, federazione. Le correzioni prima della release.
- Tutte le prove automatiche, poi quelle vere: voce, webcam, notifiche, schermo e room su Windows, macOS, iPhone e Android.
