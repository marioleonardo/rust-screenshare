# Idee e lavori per dopo

Niente di questo è iniziato. Cosa c'è già sta in [TODO.md](TODO.md).

## Prima di usarla sul serio

**Revisione di sicurezza**, fatta da qualcuno di esterno. Da guardare per primi:

- cifratura: chiavi, codice di recupero, cambio di chiave, cosa vede comunque il server
- organizzazioni: chi può fare cosa, separazione tra un'organizzazione e l'altra, permessi e custodia del token di Zitadel, eliminazione delle persone
- poi accesso, link per gli ospiti, file e controllo remoto

**Prove su computer veri**: voce, webcam e notifiche su Windows e macOS.

## Idee

**Interfaccia dell'app rifatta con GPUI**, la libreria che usa [Rusty Teams](https://github.com/danieldaeschle/rusty-teams), e confronto con quella di oggi in egui. Per ora non si fa.

- Prima una prova piccola: elenco delle chat, una conversazione lunga e un video.
- Stesso computer, stessi dati: avvio, memoria, CPU da fermi e scorrendo 10.000 messaggi, fluidità del video.
- Anche a occhio: testo, spazi, animazioni, tastiera, accessibilità.
- Si riscrive tutto solo se il guadagno si vede. La versione web non cambia.
