# Indietro

Un'app per iPhone che torna indietro in qualsiasi app, senza jailbreak. Un pulsante di AssistiveTouch, il doppio tocco sul retro o il tasto Azione fanno partire uno swipe dal bordo sinistro nell'app aperta in quel momento.

**Stato: prototipo.** Su iOS 27.2 il file di pairing, il collegamento e l'immagine sviluppatore funzionano. Lo swipe è ancora da confermare.

## Come funziona

1. L'app si collega ai servizi sviluppatore dello stesso iPhone, tramite LocalDevVPN e un file di pairing che crea da sola, come fa [idevice_pair](https://github.com/jkcoxson/idevice_pair) dal computer.
2. Usa il servizio HID di CoreDevice, quello che Xcode usa per comandare un iPhone dal Mac, con gli eventi "Indigo" che non aprono il flusso dello schermo.
3. Quando attivi il comando, invia uno swipe dal bordo sinistro. Per l'app aperta è come se lo facessi con il dito.

## Limiti

- **Serve iOS 27 o successivo.** Sulle versioni precedenti Apple rifiuta i tocchi inviati in questo modo.
- **Non può riconoscere uno swipe dal bordo destro.** iOS non lascia vedere a un'app i tocchi fatti nelle altre. Per questo serve un pulsante o il tocco sul retro.
- **Funziona dove l'app accetta lo swipe indietro.** Per le altre ci sono le azioni "Tocca il pulsante Indietro" e "Chiudi foglio".
- **Solo in verticale.**
- **Dopo ogni riavvio** bisogna riattivare LocalDevVPN e premere Prepara.

## Compilare

Serve macOS, ma basta GitHub: carica questa cartella in un repository. Il workflow `Build IPA` parte da solo sul ramo `main` e pubblica `Indietro.ipa` tra le Release. Installa l'IPA con SideStore, AltStore o simili.

## Preparare l'iPhone

1. Attiva la Modalità sviluppatore in Impostazioni → Privacy e sicurezza.
2. Installa LocalDevVPN dall'App Store e attivala.
3. In Indietro premi **Crea il file su questo iPhone**, poi vai in Impostazioni → Privacy e sicurezza → Modalità sviluppatore e tocca la voce **Indietro**. In alternativa crea il file al computer con idevice_pair (**Remote pairing**) e importalo. Con la modifica in `extra/idevice_pair-indietro.patch`, idevice_pair lo scrive direttamente nell'app.
4. In Indietro premi **Prepara**, poi **Prova lo swipe**.
5. In Comandi Rapidi crea un comando con l'azione **Indietro** e assegnalo:
   - AssistiveTouch: Impostazioni → Accessibilità → Tocco → AssistiveTouch → Tocco singolo. Tieni il pulsante sul bordo destro, perché a sinistra coprirebbe il punto da cui parte lo swipe.
   - Retro dell'iPhone: Impostazioni → Accessibilità → Tocco → Tocco posteriore.

Il file di pairing dà accesso ai servizi sviluppatore dell'iPhone: non condividerlo e non caricarlo su GitHub.

## Struttura

- `engine/`: motore Rust, con i gesti in `gesture.rs`, l'abbinamento in `pairing.rs` e la connessione in `lib.rs`
- `App/`: app SwiftUI e azioni per Comandi Rapidi
- `extra/`: la modifica per idevice_pair

## Crediti

Licenza MIT. Usa [idevice](https://github.com/jkcoxson/idevice) di Jackson Coxson. Connessione e invio dei tocchi derivano da [TapFlow](https://github.com/Hilbert0619/TapFlow). La scelta della porta segue idevice_pair. I tocchi senza flusso dello schermo seguono quanto documentato da [pymobiledevice3](https://github.com/doronz88/pymobiledevice3).
