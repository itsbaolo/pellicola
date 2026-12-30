<p align="center">
  <img src="docs/img/testata.svg" alt="Pellicola: i film del tuo server Jellyfin, su Windows" width="100%">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2024-f0b429?style=flat-square&logo=rust&logoColor=white&labelColor=1a1c23" alt="Rust, edizione 2024">
  <img src="https://img.shields.io/badge/Slint-1.19-f0b429?style=flat-square&labelColor=1a1c23" alt="Slint 1.19">
  <img src="https://img.shields.io/badge/libmpv-OpenGL_3.3-f0b429?style=flat-square&logo=mpv&logoColor=white&labelColor=1a1c23" alt="libmpv su OpenGL 3.3">
  <img src="https://img.shields.io/badge/Jellyfin-client-f0b429?style=flat-square&logo=jellyfin&logoColor=white&labelColor=1a1c23" alt="Client per Jellyfin">
</p>

**Pellicola** è un'app desktop per guardare i film del proprio server [Jellyfin](https://jellyfin.org). È nativa, scritta in Rust: niente browser incorporato, una home in stile streaming e un player che riproduce il file originale.

## Cosa sa fare

| Parte | Cosa offre |
|:---|:---|
| **Home** | In cima un film in evidenza con il suo logo, poi film da riprendere, Top 10 dei più votati, consigliati, aggiunti di recente, ultime uscite e non ancora visti; i generi sono in un menu in alto |
| **Ricerca** | Per titolo, genere, attore o sceneggiatore, anche senza accenti |
| **Schede** | Pagina nel colore della locandina, con lo sfondo del film che sfuma dietro ai testi, voti, trama, trailer, dati tecnici, cast e film simili; se il film ha più versioni si sceglie quale guardare |
| **Persone** | Foto, biografia e gli altri film presenti sul server |
| **Collezioni** | Quelle del server, riconosciute da sole: riga nella home, pagina con i film in ordine di uscita e "Fa parte di" nelle schede |
| **Menu** | Tasto destro su una locandina: riprendi, segna come visto, rimuovi da "Continua a guardare" |
| **Tastiera** | Home, filtri, generi, ricerca e schede si usano anche senza mouse |
| **Player** | Capitoli sulla barra, tracce audio, sottotitoli, ritardo di audio e sottotitoli, velocità, formato dell'immagine, schermo intero |
| **Anteprime** | Passando sulla barra del player si vede la scena, se il server ha generato le anteprime |
| **Sottotitoli** | Dimensione, colore e sfondo a scelta, ricordati sul PC |
| **Lingue** | Si parte in italiano; con un altro audio si accendono i sottotitoli italiani |
| **Ripresa** | Il punto raggiunto viene salvato sul server ogni 10 secondi |
| **Rete** | Se la connessione cade, "Riprova" riparte da dove si era |
| **Account** | Menu per aggiornare la libreria senza riavviare, con server collegato e versione dell'app |

## Come funziona

Il video e l'interfaccia condividono la stessa finestra e lo stesso contesto OpenGL: mpv disegna il fotogramma, poi Slint ci disegna sopra i comandi.

```mermaid
flowchart LR
    J[("Server Jellyfin")]
    subgraph P["Pellicola"]
        direction LR
        A["API<br/>reqwest"] --> U["Interfaccia<br/>Slint"]
        M["Player<br/>libmpv"] --> G["Finestra<br/>OpenGL 3.3"]
        U --> G
    end
    J -- "catalogo e locandine" --> A
    J -- "file originale" --> M
    M -- "punto raggiunto" --> J
```

| Tecnologia | A cosa serve |
|:---|:---|
| [Rust](https://www.rust-lang.org) | Tutta la logica dell'app |
| [Slint](https://slint.dev) | L'interfaccia, disegnata in file `.slint` |
| [libmpv](https://mpv.io) | La riproduzione, con decodifica sulla scheda video |
| [Jost](https://github.com/indestructible-type/Jost) | Il carattere dei testi, incluso nell'app (licenza OFL) |
| [reqwest](https://github.com/seanmonstar/reqwest) | Le richieste al server, fuori dal thread della finestra |
| [keyring](https://github.com/open-source-cooperative/keyring-rs) | La sessione nel Gestore credenziali di Windows: si salva il token, mai la password |

## Scaricarla

Servono Windows a 64 bit, i driver della scheda video installati e un server Jellyfin raggiungibile.

Nell'[ultima versione](https://github.com/itsbaolo/pellicola/releases/latest) ci sono due file con lo stesso programma: scegli quello che preferisci.

| | Setup | Zip |
|:---|:---|:---|
| File | `pellicola-X.Y.Z-setup.exe` | `pellicola-X.Y.Z-windows-x64.zip` |
| Per iniziare | Aprilo: installa Pellicola nel menu Start, solo per il tuo utente e senza permessi di amministratore | Estrailo in una cartella e avvia `pellicola.exe`: deve restare insieme a `libmpv-2.dll` |
| Per aggiornarla | Apri il setup della versione nuova | Sostituisci i file con quelli nuovi |
| Per toglierla | Dalle app installate di Windows | Cancella la cartella |

Al primo avvio inserisci indirizzo del server, utente e password. Aggiornando, accesso e impostazioni restano; per cancellare anche l'accesso salvato, prima di toglierla scegli **Esci** nel menu dell'account.

Il programma non ha una firma digitale, quindi al primo avvio Windows può mostrare "PC protetto da Windows": **Ulteriori informazioni**, poi **Esegui comunque**.

## Compilarla

Servono Windows e [Rust](https://rustup.rs).

1. Compila il programma:

   ```powershell
   cargo build --release
   ```

2. Copia `libmpv-2.dll` in `target\release`, accanto a `pellicola.exe`. Si trova nei pacchetti `mpv-dev-x86_64` di [mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases). Senza, l'app si apre ma non riproduce i film.

3. Avviala:

   ```powershell
   .\target\release\pellicola.exe
   ```

Setup e zip da pubblicare si creano con `powershell -ExecutionPolicy Bypass -File pacchetto.ps1`, che li mette in `target\pacchetto`. Serve [Inno Setup 6](https://jrsoftware.org/isinfo.php): `winget install JRSoftware.InnoSetup`.

## Anteprime sulla barra

Le immagini le crea Jellyfin, non l'app. Si attivano sul server, nelle impostazioni della libreria dei film, con l'estrazione delle immagini trickplay; poi vanno generate dalle attività pianificate. Con molti film può volerci parecchio.

## Tasti della libreria

| Tasto | Azione |
|:---|:---|
| <kbd>←</kbd> <kbd>→</kbd> <kbd>↑</kbd> <kbd>↓</kbd> | Si spostano tra banner, filtri, righe e barra in alto; nella scheda di un film scelgono il pulsante e scorrono |
| <kbd>Invio</kbd> | Apre ciò che è scelto; nella scheda fa partire il film |
| <kbd>Ctrl</kbd> <kbd>F</kbd> | Ricerca, anche da una scheda |
| <kbd>Esc</kbd> | Indietro; nella libreria toglie ricerca o filtro |
| Tasto indietro del mouse | Indietro, da schede e profili |

## Tasti del player

| Tasto | Azione |
|:---|:---|
| <kbd>Spazio</kbd> | Pausa e ripresa |
| <kbd>←</kbd> <kbd>→</kbd> | Indietro o avanti di 10 secondi |
| <kbd>↑</kbd> <kbd>↓</kbd> | Volume |
| <kbd>M</kbd> | Muto |
| <kbd>F</kbd> | Schermo intero |
| <kbd>I</kbd> | Informazioni tecniche |
| <kbd>Esc</kbd> | Esce dallo schermo intero, o chiude il film |

<details>
<summary><b>Com'è organizzato il codice</b></summary>

| File | Contenuto |
|:---|:---|
| `src/main.rs` | Collega interfaccia, rete e player |
| `src/jellyfin.rs` | API di Jellyfin e sessione |
| `src/player.rs` | libmpv: comandi, stato, tracce |
| `src/video.rs` | Il video disegnato sotto l'interfaccia |
| `src/details.rs` | Testi di schede e profili |
| `src/posters.rs` | Cache su disco delle locandine, colore dominante e scelta dei loghi |
| `ui/` | Interfaccia in Slint |

I test si lanciano con `cargo test`.

</details>

## Stato del progetto

In sviluppo. Per ora solo film e solo Windows; le serie TV non ci sono ancora.
## Licenza

Pellicola è software libero, con licenza [GPL-3.0](LICENSE): puoi usarla, modificarla e ridistribuirla, mantenendo la stessa licenza e il codice aperto.

<sub>Progetto personale, non affiliato a Jellyfin.</sub>
