# Idee e lavori per dopo

Niente di questo è iniziato. Cosa c'è già sta in [TODO.md](TODO.md).

## Prima di usarla sul serio

**Revisione di sicurezza**, fatta da qualcuno di esterno. Da guardare per primi:

- cifratura: chiavi, codice di recupero, cambio di chiave, cosa vede comunque il server
- organizzazioni: chi può fare cosa, separazione tra un'organizzazione e l'altra, permessi e custodia del token di Zitadel, eliminazione delle persone
- poi accesso, link per gli ospiti, file e controllo remoto

**Prove su computer veri**: voce, webcam e notifiche su Windows e macOS.

## Dispositivi e room

Da decidere insieme prima di iniziare.

**Dispositivi**

- Al primo accesso ognuno prende un nome, come `mario-portatile`, che si può cambiare. Sotto resta un codice fisso.
- L'accesso dura a lungo. In "I miei dispositivi" si vede l'elenco e si scollega un computer perso.
- La stessa persona può stare in una chiamata con più dispositivi, ognuno col suo riquadro. L'audio resta acceso su uno solo.

**Room**

- Sono i gruppi della chat, con in più la trasmissione. Ci si iscrive a più room insieme.
- Fisse per un team, salvate sul server; temporanee per un evento, con scadenza e un codice generato per entrare.
- Quando qualcuno trasmette si apre da sola una finestra. Per ogni room si sceglie: apri, avvisa o niente. Se trasmettono in più room, una finestra sola a riquadri.
- Si trasmette con un clic dal menu dell'icona, con l'ultimo schermo usato. L'icona diventa rossa. Mai senza un clic.
- In attesa consuma quanto oggi, qualunque sia il numero di room: circa 20 MB e CPU quasi a zero.

**Più server insieme**

I team hanno ognuno il proprio server, quindi questo viene prima delle room e della federazione.

- L'app resta collegata a più server, con un accesso per ognuno. Oggi ne tiene uno solo.
- Chat, chiamate e trasmissioni di tutti in un posto solo, con il nome del server accanto.
- Una sola icona e una sola finestra. Se un server non risponde, gli altri vanno avanti.
- I dati di un server non passano mai a un altro. Si misura quanto consuma con tre server in attesa.
- Serve un account su ogni server. Chi non ce l'ha aspetta la [federazione](#federazione-tra-aziende).

Ancora aperto: chi può creare room fisse, se nelle temporanee entra chi non ha un account.

**Chiave del server** salvata nel portachiavi del sistema, con un tasto per dimenticarla. Serve solo a chi non usa Zitadel.

## Versione web

Proposte, dalla più utile. Una pagina non può sostituire l'app in attesa: trasmettere chiede sempre un clic e la scelta dello schermo.

1. **Installabile**, sul telefono e sul computer, con **notifiche anche a pagina chiusa** per chiamate, messaggi e trasmissioni. Il testo del messaggio non passa dai servizi di notifica.
2. **Room**: iscriversi, entrare con un codice, vedere da sole le trasmissioni a pagina aperta.
3. **Finestrella sempre in primo piano** con lo schermo di chi trasmette, e **schermo intero**.
4. **Trasmettere con audio e webcam**, dove il browser lo permette.
5. **Frecce e cerchi** sullo schermo che si guarda, come nell'app.
6. **Telefono come secondo dispositivo**: un QR e porta webcam o microfono nella chiamata del computer.
7. **Registrare** sul proprio computer, avvisando tutti.
8. Scelta di microfono e webcam, sfondo sfocato, file più grandi di 20 MB.

Restano solo nell'app: farsi comandare, trasmettere con un clic dall'icona, trascrizione e riassunto.

Ancora aperto: se si usa più dal telefono (prima le notifiche) o dal computer (prima la finestrella), e se nelle notifiche basta "Nuovo messaggio", senza nome né testo.

## Chiamata diretta dappertutto

Oggi va diretto solo il video dello schermo, in due e tra due app. Voce, webcam e browser passano sempre dal server.

- **Tutto diretto in due**: schermo, voce, webcam e file.
- **Anche dal browser**, con WebRTC: app con browser e browser con browser.
- **In pochi**, per esempio fino a 4, da provare: ognuno manda a tutti, quindi pesa su chi trasmette. In tanti resta il server.
- Se il diretto non riesce o cade si passa dal server da soli, senza interrompere la chiamata.
- Si vede sempre se si è diretti o dal server. Chi non vuole mostrare il proprio indirizzo agli altri può spegnerlo.
- Prima si misura: ritardo, CPU e quante volte riesce su rete locale, Tailscale, casa e telefono.

## Federazione tra aziende

Aziende diverse, ognuna col suo server e il suo Zitadel, che si parlano come in Teams. Si parte solo dopo dispositivi e room, e con una revisione di sicurezza.

**Come funziona**

- Ognuno accede solo a casa propria. I server si parlano tra loro con chiavi firmate: accessi e token non escono mai.
- Spenta di base. Un'azienda ne invita un'altra e tutte e due devono dire sì; ognuna può interrompere quando vuole, con effetto subito.
- Chi amministra sceglie chi può parlare con l'esterno e cosa si può fare: chat, chiamate, schermo, file, controllo remoto.
- Una persona esterna si cerca solo con l'indirizzo completo, come `nome@azienda.it`. Le rubriche non si vedono.
- Il primo messaggio di uno sconosciuto si accetta o si blocca. Chi è esterno ha sempre un'etichetta col nome dell'azienda.

**A passi**

1. Chat e presenza tra due server.
2. Chiamate e schermo: il video passa una volta sola tra i due server.
3. Room condivise: stanno sul server di chi le crea, e l'altra azienda aggiunge le sue persone.

**Da decidere**: dove restano cronologia e file di una chat tra due aziende, e se tra aziende la cifratura completa è obbligatoria. Il controllo remoto da esterni resta spento finché non lo accende chi amministra.

Per i dati personali che passano da un'azienda all'altra serve il parere di chi segue la parte legale.

## Idee

**Interfaccia dell'app rifatta con GPUI**, la libreria che usa [Rusty Teams](https://github.com/danieldaeschle/rusty-teams), e confronto con quella di oggi in egui. Per ora non si fa.

- Prima una prova piccola: elenco delle chat, una conversazione lunga e un video.
- Stesso computer, stessi dati: avvio, memoria, CPU da fermi e scorrendo 10.000 messaggi, fluidità del video.
- Anche a occhio: testo, spazi, animazioni, tastiera, accessibilità.
- Si riscrive tutto solo se il guadagno si vede. La versione web non cambia.
