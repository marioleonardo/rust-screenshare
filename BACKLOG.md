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

Ancora aperto: se i team possono stare in organizzazioni diverse, chi può creare room fisse, se nelle temporanee entra chi non ha un account.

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

## Idee

**Interfaccia dell'app rifatta con GPUI**, la libreria che usa [Rusty Teams](https://github.com/danieldaeschle/rusty-teams), e confronto con quella di oggi in egui. Per ora non si fa.

- Prima una prova piccola: elenco delle chat, una conversazione lunga e un video.
- Stesso computer, stessi dati: avvio, memoria, CPU da fermi e scorrendo 10.000 messaggi, fluidità del video.
- Anche a occhio: testo, spazi, animazioni, tastiera, accessibilità.
- Si riscrive tutto solo se il guadagno si vede. La versione web non cambia.
