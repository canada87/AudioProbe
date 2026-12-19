# CLAUDE.md — AudioProbe

Registratore di call per Windows, compagno di [AudioVault](../AudioVault/CLAUDE.md): cattura microfono +
audio del PC in un'unica traccia, riconosce quando parte una call e propone di registrare, e consegna
il file al vault con titolo, tag e partecipanti. Repo: `canada87/AudioProbe`.

**Stato:** la barretta registra (mic + speaker in un mkv AAC nella cartella di lavoro, pausa, stop) e gestisce
dispositivi e preferiti. La finestra principale elenca le registrazioni, modifica titolo/tag/partecipanti
(suggerimenti dal vault) e consegna con Salva (JSON + audio). Il riconoscimento delle call propone di
registrare e, a fine call, di fermare (mai da solo). Avviso di silenzio (10 s) e avvio con Windows: la v1 della
SPEC è completa. Tutto il progetto è in [SPEC.md](SPEC.md).

## Regole che non si toccano
- Trascrizione, LLM e archivio stanno **solo nel vault**. AudioProbe registra e basta.
- Il vault è **facoltativo**: senza URL configurato tutto deve funzionare.
- Verso il vault si scrive **solo con file** (`<base>.mkv` + `<base>.json` nella cartella di destinazione);
  l'API del vault si usa solo in lettura (tag, contatti).
- Nome file `YYYY-MM-DD HH-MM-SS.(mkv|mp4)`, nient'altro: è l'unico che il watcher del vault accetta.
- Si registra nella cartella di lavoro locale e si consegna solo al Salva, JSON prima dell'audio.

## Stack
Tauri 2 + Svelte; Rust con `cpal` (WASAPI) e `rubato`; ffmpeg come sidecar. Release con
`tauri-action` sui tag `vX.Y.Z`.

## Dove sta cosa
- `src-tauri/src/audio.rs` — elenco dispositivi e monitor dei livelli: il microfono è uno stream di input,
  lo speaker è il loopback WASAPI (stream di input aperto su un dispositivo di uscita). Gli stream vivono
  in un thread proprio; l'evento `levels` (picco 0..1 di mic e speaker) parte ogni 50 ms. Ogni 2 s il
  thread controlla i predefiniti di Windows e, se cambiano, emette `default-changed` una volta: la UI mostra
  un avviso ("Usa questo" / "Ignora"). Se cambia l'elenco dei dispositivi emette `devices-changed` e la UI
  propone il preferito migliore presente. **Mai cambiare dispositivo da soli**: lo decide l'utente.
  Ogni stream mette il suo audio (mono 48 kHz) in una coda; ogni 50 ms il thread ne prende la stessa quantità
  da entrambe (a orologio), le somma e le passa al registratore.
- `src-tauri/src/settings.rs` — `settings.json` nella cartella config dell'app (preferiti, destinazione,
  formato, URL del vault); si salva intero. Chiavi nuove con `#[serde(default)]` (o nel `Default` a mano),
  così i file vecchi si caricano ancora.
- `src-tauri/src/mix.rs` — resampler lineare, downmix, `take` (zeri se manca, scarta se in anticipo). Testato.
- `src-tauri/src/record.rs` — `Recorder` condiviso col monitor (sopravvive al cambio di dispositivo):
  scrive PCM f32 nello stdin di ffmpeg, che produce AAC/mkv. Stop = chiudere stdin e aspettare ffmpeg.
- `src-tauri/src/library.rs` — storico (`history.json` nella cartella config) e Salva: scrive `<base>.json`,
  poi l'audio come `.part` (copia, o remux in mp4 con ffmpeg) e lo rinomina; poi cancella la copia locale.
  `list_recordings` ripesca i file rimasti nella cartella di lavoro (crash) e salta quello in registrazione.
- `src-tauri/src/calls.rs` — riconoscimento call (provato con Teams nuovo: `ms-teams.exe`; il titolo sta su un
  altro processo con lo stesso exe, per questo si cercano le finestre per exe): ogni 2 s le sessioni WASAPI di cattura attive (chi usa un
  microfono adesso), confrontate con `call_apps`; evento `call` ({app} o null) a ogni giro. `Calls::current`
  dà app e titolo finestra al via della registrazione. Il registro `ConsentStore` **non** funziona più su
  questo Windows: non tornarci.
- `src/routes/+page.svelte` — la barretta (finestra `main`). `src/routes/home/+page.svelte` — finestra
  principale (`home`, nascosta all'avvio; chiuderla la nasconde, `quit` chiude l'app). SvelteKit statico con
  `prerender`: un html per finestra. I settings li salvano entrambe le finestre: ognuna rilegge il file e
  cambia solo le sue chiavi.
- `.github/workflows/release.yml` — tag `vX.Y.Z` → installer NSIS nella GitHub Release. La versione deve
  coincidere in `package.json`, `src-tauri/Cargo.toml` e `src-tauri/tauri.conf.json`, altrimenti la build si ferma.

## Comandi
ffmpeg va accanto all'app (`bundle.externalBin`): prima di `tauri dev`/`build` serve il file
`src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe` (non versionato; in CI lo mette Chocolatey).
In locale: copiare il **vero** `ffmpeg.exe` (con scoop: `~/scoop/apps/ffmpeg/current/bin/ffmpeg.exe`, non lo shim).
```powershell
npm install
npm run tauri dev                                         # app in sviluppo
npm run check                                             # tipi Svelte/TS
cargo test --manifest-path src-tauri/Cargo.toml           # test Rust
cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --nocapture   # dispositivi veri + ffmpeg/ffprobe su PATH
cargo test --manifest-path src-tauri/Cargo.toml print_mic_sessions -- --ignored --nocapture   # chi usa il microfono ora, con titoli finestra
```

## Insidie
- cpal 0.18: i dispositivi si identificano con `DeviceId` (stringa stabile, `parse()` / `device_by_id`), il nome
  è `device.to_string()`. Si gestisce solo audio f32 (il formato condiviso di WASAPI).
- Il loopback non manda dati quando il PC non suona nulla: barretta speaker ferma = normale in silenzio.
- All'avvio di uno stream WASAPI capita un "buffer underrun or overrun": è innocuo.
- L'avvio con Windows registra l'exe **che lo attiva**: attivarlo da `tauri dev` mette in avvio l'exe di sviluppo
  (stessa voce di quello installato). Provarlo solo sulla versione installata.
