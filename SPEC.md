# AudioProbe — specifica

Programma desktop Windows leggero che registra le call (microfono + audio del PC) e le consegna ad
AudioVault con titolo, tag e partecipanti. **Trascrizione, LLM e archivio stanno solo nel vault.**
Il vault è facoltativo: senza, AudioProbe è un registratore completo.

Decisioni prese con l'utente il 2026-12-19.

## Funzioni

### Registrazione
- Due sorgenti: un **microfono** (ingresso) e uno **speaker** (uscita, catturata in loopback WASAPI).
  Si scelgono nel pannello della barretta e si possono cambiare **durante** la registrazione.
- **Scelta dei dispositivi** (decisa con l'utente):
  - all'avvio vince il primo **preferito** presente (stella ★ nel pannello, priorità = ordine in cui si
    sono messe le stelle), altrimenti il predefinito di Windows;
  - AudioProbe **non cambia mai dispositivo da solo**: se Windows cambia il predefinito, o compare un
    preferito migliore di quello in uso, mostra un avviso con "Usa questo" / "Ignora";
  - se il dispositivo in uso si spegne o si scollega, compare un errore e si sceglie un altro.
- **Una traccia unica**: mic e speaker mixati, come fa oggi OBS (è quello che parakeet trascrive).
- **Formati**: solo quelli che il vault accetta, `mkv` (default) e `mp4`. Audio AAC, mono, 48 kHz,
  come OBS (formato già provato con parakeet).
- Pausa / ripresa / stop.
- Mix: ogni dispositivo viene portato a mono 48 kHz (interpolazione lineare) e i due flussi si sommano
  allineati all'orologio, 100 ms dietro il tempo reale; il loopback in silenzio dà zeri.
  Limite noto: con gli altoparlanti (senza cuffie) il microfono riprende anche l'audio della call, che
  nel file risulta doppio e leggermente sfasato. Nessuna cancellazione dell'eco per ora.
- Si registra sempre in una **cartella di lavoro locale** (`%LOCALAPPDATA%\com.canada87.audioprobe\in-corso`),
  in mkv: il file resta leggibile anche se il PC si spegne a metà. Il file finisce nella cartella di
  destinazione solo al **Salva** (vedi sotto), così il watcher del vault non prende mai un file a metà
  (con la pausa il file smette di crescere e il watcher lo crederebbe finito).

### Feedback del suono
- Livello di ogni canale ~20 volte/s → due barrette (mic, speaker) nell'overlay.
- Avviso se un canale resta sotto -60 dB per 10 s di registrazione: è il segnale del dispositivo
  sbagliato. Una volta sola per canale e registrazione (stare zitti mentre si ascolta è normale); sparisce
  da solo quando torna il suono; cambiando dispositivo il conteggio riparte.

### Riconoscimento della call
- Ogni 2 s si chiede a Windows quali processi stanno catturando da un microfono **adesso**: sessioni
  audio WASAPI attive su tutti i dispositivi di cattura (`IAudioSessionManager2`), con il pid del processo.
  Si ignora AudioProbe stesso.
  (La SPEC prevedeva le chiavi di registro `CapabilityAccessManager\ConsentStore\microphone`: sul PC
  dell'utente, Windows 11 build 26300, non si aggiornano più dal 2026-10-15. Abbandonate il 2026-12-19.)
- Se il nome dell'eseguibile contiene una delle app da sorvegliare (default: `teams`, `zoom`,
  `ciscocollabhost`/`atmgr`/`webex` per Webex, `chrome`, `msedge`, `firefox`, `zen`) e non si sta già
  registrando → l'overlay propone "Registrare?". Rifiutato → non ripropone finché quella call non finisce.
- Fine della call (l'app rilascia il mic) mentre si registra → l'overlay propone lo stop, non lo fa da solo
  (confermato con l'utente il 2026-12-19: la stessa regola dei dispositivi, Probe propone e l'utente decide).
- Interruttore nei settings per spegnere il riconoscimento.

### Titolo e partecipanti
- **Titolo**: al via della registrazione, il titolo della finestra del processo della call (quella in primo
  piano se è sua, altrimenti la prima), senza il nome dell'app (`… | Microsoft Teams`, `… - Google Chrome`).
  Precompilato, sempre modificabile. Nel JSON va anche `app` (la parola della lista che ha riconosciuto la call).
- **Partecipanti**: v1 **a mano**, con suggerimenti dai contatti del vault (se configurato).
  Lettura automatica della lista partecipanti di Teams (UI Automation): esperimento dopo la v1,
  fragile perché si rompe con gli aggiornamenti di Teams.
- **Tag**: suggeriti da quelli del vault; si possono scrivere tag nuovi (li crea il vault all'import).
  Il vault salva tutti i tag in minuscolo: Probe li mostra e li scrive già in minuscolo.

### Overlay
Finestrella senza bordi, sempre sopra a tutto, trascinabile, ricorda la posizione.
Contiene: stato (in ascolto / proposta / registra / pausa), tempo, pausa, stop, menu mic e menu speaker,
le due barrette. Diventa la proposta "Registrare?" quando parte una call.

### Finestra principale
- **Resoconto**: elenco delle registrazioni fatte con AudioProbe: data, ora, durata, titolo, tag,
  partecipanti, stato (`da salvare` / `salvata`).
- **Da salvare** = registrazione ferma ma non ancora consegnata: si modificano titolo, tag e partecipanti,
  poi **Salva** o **Scarta**. Al riavvio, i file rimasti nella cartella di lavoro (es. dopo un crash)
  ricompaiono qui.
- **Salvata** = consegnata alla cartella di destinazione. Da qui in poi si modifica **nel vault**
  (link al vault se l'URL è configurato). Prima del salvataggio comanda Probe, dopo comanda il vault.
- Allo stop la finestra principale si apre sulla registrazione appena chiusa. Le modifiche si salvano
  nello storico mentre si scrive; "Riascolta" apre il file locale nel lettore di Windows.
- Dopo il Salva la copia locale si cancella.
- Storico in un file JSON locale (`%APPDATA%\com.canada87.audioprobe\history.json`), niente database.
- Chiudere la finestra principale la nasconde soltanto; si esce dall'app dalla barretta.

### Settings (`%APPDATA%\com.canada87.audioprobe\settings.json`)
| Chiave | Default |
|---|---|
| microfoni / speaker preferiti (`preferred_mics`, `preferred_speakers`, in ordine) | nessuno |
| cartella di destinazione | — (obbligatoria; oggi è la cartella `records` dove salva OBS) |
| formato | `mkv` (`mkv` \| `mp4`) |
| URL del vault | vuoto = nessun vault |
| riconoscimento call | acceso |
| app da sorvegliare | Teams, Zoom, Webex, browser |
| avvio con Windows | spento (non sta in `settings.json`: è la voce Run di Windows, via `tauri-plugin-autostart`) |

## Consegna al vault: file JSON accanto alla registrazione

Al **Salva**, in quest'ordine:
1. scrive `<base>.json` nella cartella di destinazione;
2. copia/converte l'audio come `<base>.mkv.part` (o `.mp4.part`) nella stessa cartella e, solo a copia
   finita, lo rinomina in `<base>.mkv`. La copia verso il NAS non è istantanea: col nome `.part` il vault
   non la vede (accetta solo `.mkv`/`.mp4`) e non legge mai un file a metà.

Così l'audio compare nella cartella **sempre dopo** il suo JSON. Il vault legge il JSON nel momento in cui
prende in carico l'audio (`processFile`: evento del watcher, scansione all'avvio o scansione manuale),
quindi non importa quando avviene la scansione. Un JSON che arrivasse **dopo** l'import dell'audio verrebbe
ignorato: con quest'ordine non succede.
Finché la registrazione non è salvata (anche per giorni), l'audio resta nella cartella di lavoro locale e il
vault non la vede.

`<base>` = `YYYY-MM-DD HH-MM-SS` dell'inizio, ora locale del PC: è il **solo** nome che il watcher del
vault accetta (`/^\d{4}-\d{2}-\d{2} \d{2}-\d{2}-\d{2}\.(mp4|mkv)$/`). Il titolo **non** va nel nome:
lo aggiunge il vault quando rinomina il file.

```json
{
  "version": 1,
  "title": "Sprint review cliente X",
  "tags": ["cliente-x", "sprint"],
  "participants": [
    { "name": "Mario Rossi", "email": "mario.rossi@example.com" },
    { "name": "Giulia Bianchi" }
  ],
  "app": "teams",
  "started_at": "2026-12-19T10:30:00+01:00",
  "ended_at": "2026-12-19T11:12:40+01:00"
}
```
Tutti i campi tranne `version` sono facoltativi. Senza vault il JSON resta lì come scheda della registrazione.

Il vault, se configurato, si usa **solo in lettura**: `GET /api/tags` e `GET /api/contacts` per i
suggerimenti, con cache locale per quando è irraggiungibile (chiamate fatte dalla finestra: il vault
ha CORS aperto). Nessuna scrittura via API (le API del vault
non hanno autenticazione).

## Modifiche ad AudioVault (lavoro nel repo AudioVault)

1. **Import del JSON** in `watcher.ts` → `processFile`: dopo l'insert del record, se esiste `<base>.json`:
   - `title` → stesso effetto del titolo dato dall'interfaccia (`renameAudioFile(id, title)`);
   - `tags` → per nome, senza distinzione di maiuscole; quelli mancanti si creano;
   - `participants` → contatto cercato per email, poi per nome; se manca si crea;
   - JSON non valido → si logga e si importa solo l'audio (mai perdere la registrazione).
   Il JSON resta nella cartella (nessuna cancellazione).
2. **Partecipanti per registrazione**: tabella `record_contacts (record_id, contact_id)` con cascade,
   API per leggerli/modificarli, sezione nel dettaglio della registrazione.
3. **Contatti ereditati dai progetti**: i contatti di un progetto = quelli aggiunti a mano
   (`project_contacts`, che restano com'è) **più** i partecipanti delle registrazioni del progetto.
   Calcolati in lettura (unione), non copiati; l'interfaccia mostra la provenienza
   (manuale / da registrazione) e si rimuovono solo quelli manuali.
4. Se serve, esporre i partecipanti negli strumenti MCP.

## Stack e build

- **Tauri 2 + Svelte**, audio in Rust: `cpal` (WASAPI, loopback sull'uscita), `rubato` per portare
  mic e speaker alla stessa frequenza prima del mix.
- **ffmpeg** incluso come sidecar Tauri (`externalBin`): riceve il PCM mixato su stdin e scrive l'mkv;
  al Salva converte in mp4 se richiesto. In CI si scarica una build fissata con checksum.
- Autostart con `tauri-plugin-autostart`.
- **Release**: push di un tag `vX.Y.Z` → GitHub Action (`tauri-apps/tauri-action`) costruisce
  l'installer NSIS e lo allega alla GitHub Release. Installer non firmato (SmartScreen avvisa; ok,
  l'utente è amministratore del PC).

## Fuori dalla v1
Aggiornamento automatico dell'app, firma del codice, tracce separate mic/speaker, partecipanti automatici,
formati diversi da mkv/mp4, macOS/Linux.

## Da verificare per primo (prototipo)
- Loopback `cpal` con le cuffie/dispositivi reali dell'utente, anche cambiando dispositivo a registrazione in corso.
- Deriva tra i clock di mic e speaker su una call di 1 h (mix ancora allineato?).
- Sessioni audio e titolo finestra del Teams nuovo sul PC aziendale (sonda: `cargo test print_mic_sessions
  -- --ignored --nocapture` durante una call). Se l'audio di Teams girasse in un processo WebView2
  (`msedgewebview2.exe`) il nome dell'exe non conterrebbe "teams".
