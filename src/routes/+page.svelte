<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow, currentMonitor, LogicalSize, PhysicalPosition } from "@tauri-apps/api/window";
  import { onMount } from "svelte";

  type Dev = { id: string; name: string };
  type Devices = { inputs: Dev[]; outputs: Dev[]; default_input: string | null; default_output: string | null };

  type Channel = "mic" | "speaker";
  type Settings = { preferred_mics: string[]; preferred_speakers: string[] };
  // A device the user may want to switch to: the new Windows default, or a preferred device that appeared.
  type Notice = { id: string; preferred: boolean };

  type Rec = { secs: number; paused: boolean } | null;
  const APP_NAMES: Record<string, string> = {
    teams: "Teams", zoom: "Zoom", ciscocollabhost: "Webex", atmgr: "Webex", webex: "Webex",
    chrome: "Chrome", msedge: "Edge", firefox: "Firefox", zen: "Zen",
  };
  const appName = (a: string) => APP_NAMES[a] ?? a;

  const W = 326; // logical px
  const PREF = { mic: "preferred_mics", speaker: "preferred_speakers" } as const;
  // A channel's signal bar i lights up when the level passes STEPS[i] (% of the -60..0 dB scale).
  const STEPS = [10, 35, 60, 85];
  // Below -60 dB for 10 s of recording = probably the wrong device (or a muted one).
  const SILENT = 0.001;
  const SILENT_SECS = 10;

  const win = getCurrentWindow();
  let devices = $state<Devices>({ inputs: [], outputs: [], default_input: null, default_output: null });
  let mic = $state("");
  let speaker = $state("");
  let levels = $state<{ mic: number; speaker: number; rec: Rec }>({ mic: 0, speaker: 0, rec: null });
  const rec = $derived(levels.rec);
  let error = $state("");
  let open = $state(false);
  let settings = $state<Settings>({ preferred_mics: [], preferred_speakers: [] });
  // Per channel, waiting for the user to take it or ignore it. We never switch on our own.
  let notices = $state<Partial<Record<Channel, Notice>>>({});
  let contentH = $state(44);
  // Call detection only proposes: start when a call begins, stop when it ends. The user decides.
  let callApp = $state<string | null>(null);
  let declined = $state(false); // "No" to this call: not asked again until it ends
  let callEnded = $state<string | null>(null); // the call ended while recording
  const proposeStart = $derived(!!callApp && !rec && !declined);
  const proposeStop = $derived(!!callEnded && !!rec);
  // Per channel: recorded seconds of the last sound, and whether the warning was already shown in this
  // recording (once only: being quiet while listening is normal, the warning would keep coming back).
  let heard = { mic: 0, speaker: 0 };
  let warned = { mic: false, speaker: false };
  let silent = $state<Partial<Record<Channel, boolean>>>({});
  const showPanel = $derived(
    open || !!error || !!notices.mic || !!notices.speaker || proposeStart || proposeStop || !!silent.mic || !!silent.speaker,
  );
  function watchSilence(l: { mic: number; speaker: number; rec: Rec }) {
    if (!l.rec) {
      heard = { mic: 0, speaker: 0 };
      warned = { mic: false, speaker: false };
      silent = {};
      return;
    }
    if (l.rec.paused) return;
    for (const ch of ["mic", "speaker"] as Channel[]) {
      if (l[ch] > SILENT) {
        heard[ch] = l.rec.secs;
        silent[ch] = false; // sound is back: the warning goes away by itself
      } else if (!warned[ch] && l.rec.secs - heard[ch] >= SILENT_SECS) {
        warned[ch] = silent[ch] = true;
      }
    }
  }

  const pct = (p: number) => Math.max(0, Math.min(100, ((20 * Math.log10(p || 1e-6) + 60) / 60) * 100));
  const two = (n: number) => String(n).padStart(2, "0");
  const clock = (s: number) => {
    const t = Math.floor(s);
    const hms = t >= 3600 ? [Math.floor(t / 3600), Math.floor(t / 60) % 60, t % 60] : [Math.floor(t / 60), t % 60];
    return hms.map(two).join(":");
  };

  // Recording commands: the state shown comes back from Rust with every `levels` event.
  async function call(cmd: string, args?: Record<string, unknown>) {
    try {
      return await invoke<string>(cmd, args);
    } catch (e) {
      error = String(e);
    }
  }
  // Stopping opens the main window on the new recording (title, tags, participants, Save).
  async function recStart() {
    callEnded = null;
    await call("start_recording");
  }
  async function recStop() {
    callEnded = null;
    await call("stop_recording");
  }
  async function quit() {
    if (rec) await recStop(); // close the file properly before leaving
    invoke("quit"); // the main window is only hidden: leave the whole app
  }

  async function start() {
    error = "";
    try {
      await invoke("start_monitor", { mic: mic || null, speaker: speaker || null });
    } catch (e) {
      error = String(e);
      open = true;
    }
  }

  // Devices come and go (Bluetooth headphones), so the list is read again whenever it is shown.
  async function loadDevices() {
    try {
      devices = await invoke<Devices>("list_devices");
    } catch (e) {
      error = String(e);
    }
  }

  const listOf = (ch: Channel) => (ch === "mic" ? devices.inputs : devices.outputs);
  const current = (ch: Channel) => (ch === "mic" ? mic : speaker);
  const nameOf = (ch: Channel, id: string | undefined) =>
    listOf(ch).find((d) => d.id === id)?.name ?? "un altro dispositivo";
  // First preferred device that is present now.
  const pick = (ch: Channel) => settings[PREF[ch]].find((id) => listOf(ch).some((d) => d.id === id));
  const rank = (ch: Channel, id: string) => settings[PREF[ch]].indexOf(id) + 1; // 0 = not preferred

  // A new device gets its own 10 s before being judged.
  function resetSilence(ch: Channel) {
    heard[ch] = levels.rec?.secs ?? 0;
    warned[ch] = false;
    silent[ch] = false;
  }

  function take(ch: Channel) {
    resetSilence(ch);
    const id = notices[ch]!.id;
    if (ch === "mic") mic = id;
    else speaker = id;
    notices[ch] = undefined;
    start();
  }

  // Star toggles the selected device in the preferred list; priority = order in which they were starred.
  async function togglePreferred(ch: Channel) {
    const id = current(ch);
    // The main window saves other keys of the same file: start from what is on disk.
    settings = await invoke<Settings>("get_settings");
    const list = settings[PREF[ch]];
    settings[PREF[ch]] = list.includes(id) ? list.filter((x) => x !== id) : [...list, id];
    try {
      await invoke("save_settings", { settings });
    } catch (e) {
      error = `Impostazioni non salvate: ${e}`;
    }
  }

  // The window is only as big as what it shows, so clicks around the pill reach the desktop.
  $effect(() => {
    win.setSize(new LogicalSize(W, contentH));
  });

  $effect(() => {
    if (open) loadDevices();
  });

  onMount(() => {
    // Start at the top centre of the screen.
    (async () => {
      const m = await currentMonitor();
      const size = await win.outerSize();
      if (m) {
        const x = m.position.x + Math.round((m.size.width - size.width) / 2);
        await win.setPosition(new PhysicalPosition(x, m.position.y + Math.round(12 * m.scaleFactor)));
      }
    })();
    // A present preferred device wins over the Windows default.
    (async () => {
      settings = await invoke<Settings>("get_settings");
      await loadDevices();
      mic = pick("mic") ?? devices.default_input ?? "";
      speaker = pick("speaker") ?? devices.default_output ?? "";
      start();
    })();
    const unlisten = [
      listen<{ mic: number; speaker: number; rec: Rec }>("levels", (e) => {
        levels = e.payload;
        watchSilence(e.payload);
      }),
      listen<string>("recording-error", (e) => (error = e.payload)),
      listen<{ app: string } | null>("call", (e) => {
        const was = callApp;
        callApp = e.payload?.app ?? null;
        if (callApp) callEnded = null;
        else {
          declined = false;
          if (was && rec) callEnded = was;
        }
      }),
      // The chosen device stopped (turned off, unplugged): show it, the user picks another one.
      listen<string>("stream-error", (e) => {
        error = e.payload;
        loadDevices();
      }),
      // Windows switched its default (e.g. headphones on): warn, never switch on our own.
      listen<Partial<Record<Channel, string | null>>>("default-changed", (e) => {
        loadDevices();
        for (const ch of ["mic", "speaker"] as Channel[]) {
          const id = e.payload[ch];
          if (id && id !== current(ch)) notices[ch] = { id, preferred: false };
        }
      }),
      // A device came or went: if a better preferred one is now present, offer it.
      listen("devices-changed", async () => {
        await loadDevices();
        for (const ch of ["mic", "speaker"] as Channel[]) {
          const best = pick(ch);
          if (best && best !== current(ch)) notices[ch] = { id: best, preferred: true };
        }
      }),
    ];
    return () => unlisten.forEach((u) => u.then((f) => f()));
  });
</script>

{#snippet signal(label: string, peak: number)}
  <span class="signal" role="meter" aria-label="Livello {label}" aria-valuemin="0" aria-valuemax="100"
    aria-valuenow={Math.round(pct(peak))}>
    {#each STEPS as step, i (step)}
      <i class:lit={pct(peak) > step} style="height: {5 + i * 4}px"></i>
    {/each}
  </span>
{/snippet}

<div bind:offsetHeight={contentH}>
<div class="pill" data-tauri-drag-region>
  <span class="dot" class:recording={rec && !rec.paused} class:paused={rec?.paused}
    title={rec ? (rec.paused ? "In pausa" : "Sta registrando") : "In ascolto"} data-tauri-drag-region></span>
  <span class="time" class:live={rec} data-tauri-drag-region>{clock(rec?.secs ?? 0)}</span>
  <span class="sep"></span>

  <span class="channel" title="Microfono" data-tauri-drag-region>
    <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3" /><path d="M5 11a7 7 0 0 0 14 0M12 18v3" /></svg>
    {@render signal("microfono", levels.mic)}
  </span>
  <span class="channel" title="Speaker" data-tauri-drag-region>
    <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M11 5 6 9H3v6h3l5 4z" /><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13" /></svg>
    {@render signal("speaker", levels.speaker)}
  </span>
  <span class="sep"></span>

  {#if rec}
    <button aria-label={rec.paused ? "Riprendi" : "Pausa"} title={rec.paused ? "Riprendi" : "Pausa"}
      onclick={() => call("pause_recording", { paused: !rec.paused })}>
      {#if rec.paused}
        <svg viewBox="0 0 24 24" aria-hidden="true" class="solid"><path d="M8 5v14l11-7z" /></svg>
      {:else}
        <svg viewBox="0 0 24 24" aria-hidden="true" class="solid"><rect x="6" y="5" width="4" height="14" rx="1" /><rect x="14" y="5" width="4" height="14" rx="1" /></svg>
      {/if}
    </button>
    <button aria-label="Stop" title="Stop" onclick={recStop}>
      <svg viewBox="0 0 24 24" aria-hidden="true" class="solid"><rect x="6" y="6" width="12" height="12" rx="2" /></svg>
    </button>
  {:else}
    <button class="rec" aria-label="Registra" title="Registra" onclick={recStart}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="6" /></svg>
    </button>
  {/if}
  <button class="icon" aria-label="Dispositivi e opzioni" aria-expanded={open} onclick={() => (open = !open)}>
    <svg viewBox="0 0 24 24" aria-hidden="true" class:flip={open}><path d="m6 9 6 6 6-6" /></svg>
  </button>
</div>

{#snippet notice(ch: Channel, what: string)}
  {@const n = notices[ch]}
  {#if n}
    <div class="notice" role="alert">
      {#if n.preferred}
        <span>Il preferito <b>{nameOf(ch, n.id)}</b> è disponibile come {what}.</span>
      {:else}
        <span>Windows ora usa <b>{nameOf(ch, n.id)}</b> come {what}.</span>
      {/if}
      <span class="actions">
        <button onclick={() => take(ch)}>Usa questo</button>
        <button onclick={() => (notices[ch] = undefined)}>Ignora</button>
      </span>
    </div>
  {/if}
{/snippet}

{#snippet chooser(ch: Channel, label: string, defaultId: string | null)}
  {@const sel = current(ch)}
  <label for={ch}>{label}</label>
  <div class="row">
    <select
      id={ch}
      value={sel}
      onchange={(e) => {
        if (ch === "mic") mic = e.currentTarget.value;
        else speaker = e.currentTarget.value;
        notices[ch] = undefined;
        resetSilence(ch);
        start();
      }}
    >
      {#each listOf(ch) as d (d.id)}
        <option value={d.id}>
          {rank(ch, d.id) ? `★${rank(ch, d.id)} ` : ""}{d.name}{d.id === defaultId ? " (predefinito)" : ""}
        </option>
      {/each}
    </select>
    <button
      class="star"
      class:on={rank(ch, sel) > 0}
      aria-pressed={rank(ch, sel) > 0}
      aria-label="Preferito per {label.toLowerCase()}"
      title={rank(ch, sel) ? `Preferito n. ${rank(ch, sel)}: togli` : "Rendi preferito (scelto all'avvio se presente)"}
      onclick={() => togglePreferred(ch)}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1L3.2 9.5l6.1-.9z" /></svg>
    </button>
  </div>
{/snippet}

{#if showPanel}
  <div class="panel">
    {#if proposeStart}
      <div class="propose" role="alert">
        <span>Call in corso su <b>{appName(callApp!)}</b>. Registrare?</span>
        <span class="actions">
          <button class="go" onclick={recStart}>Registra</button>
          <button onclick={() => (declined = true)}>No</button>
        </span>
      </div>
    {/if}
    {#if proposeStop}
      <div class="propose" role="alert">
        <span>La call su <b>{appName(callEnded!)}</b> sembra finita. Fermare la registrazione?</span>
        <span class="actions">
          <button class="go" onclick={recStop}>Ferma</button>
          <button onclick={() => (callEnded = null)}>Continua</button>
        </span>
      </div>
    {/if}
    {#each [["mic", "Il microfono"], ["speaker", "Lo speaker"]] as [ch, what] (ch)}
      {#if silent[ch as Channel]}
        <div class="notice" role="alert">
          <span>{what} <b>{nameOf(ch as Channel, current(ch as Channel))}</b> non riceve suono da {SILENT_SECS} s. È quello giusto?</span>
          <span class="actions">
            <button onclick={() => (silent[ch as Channel] = false)}>Va bene così</button>
          </span>
        </div>
      {/if}
    {/each}
    {@render notice("mic", "microfono")}
    {@render notice("speaker", "speaker")}
    <div class="field">{@render chooser("mic", "Microfono", devices.default_input)}</div>
    <div class="field">{@render chooser("speaker", "Speaker", devices.default_output)}</div>
    {#if error}<p class="error">{error}</p>{/if}
    <button class="wide" onclick={() => invoke("show_home")}>Registrazioni e impostazioni</button>
    <button class="wide quit" onclick={quit}>{rec ? "Ferma la registrazione ed esci" : "Esci da AudioProbe"}</button>
  </div>
{/if}
</div>

<style>
  :global(html),
  :global(body) {
    margin: 0;
    background: transparent;
    overflow: hidden;
    font-family: "Segoe UI Variable", "Segoe UI", system-ui, sans-serif;
    font-size: 13px;
    color: #e2e8f0;
    user-select: none;
  }
  .pill {
    box-sizing: border-box;
    height: 44px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 6px 0 14px;
    background: #141c27;
    border: 1px solid #2a3a4f;
    border-radius: 12px;
    cursor: grab;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #64748b;
  }
  .dot.recording {
    background: #f43f5e;
    animation: pulse 1.4s ease-in-out infinite;
  }
  .dot.paused {
    background: #f59e0b;
  }
  @keyframes pulse {
    50% {
      opacity: 0.35;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .dot.recording {
      animation: none;
    }
  }
  .time {
    font-variant-numeric: tabular-nums;
    font-weight: 600;
    color: #94a3b8;
    min-width: 38px;
  }
  .time.live {
    color: #e2e8f0;
  }
  svg.solid {
    fill: currentColor;
    stroke: none;
  }
  .sep {
    width: 1px;
    height: 20px;
    background: #2a3a4f;
  }
  .channel {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  svg {
    width: 18px;
    height: 18px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .channel svg {
    color: #94a3b8;
  }
  .signal {
    display: flex;
    align-items: flex-end;
    gap: 2px;
    height: 18px;
  }
  .signal i {
    width: 3px;
    border-radius: 1px;
    background: #334155;
    transition: background 80ms;
  }
  .signal i.lit {
    background: #2dd4bf;
  }
  button {
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    padding: 0;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: #cbd5e1;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    background: #1f2a3a;
  }
  button:focus-visible {
    outline: 2px solid #2dd4bf;
  }
  button:disabled {
    cursor: not-allowed;
    opacity: 0.45;
  }
  .rec svg {
    fill: #f43f5e;
    stroke: none;
  }
  .icon {
    width: 24px;
  }
  .flip {
    transform: rotate(180deg);
  }
  .panel {
    box-sizing: border-box;
    margin-top: 6px;
    padding: 12px;
    display: grid;
    gap: 10px;
    background: #141c27;
    border: 1px solid #2a3a4f;
    border-radius: 12px;
  }
  .field {
    display: grid;
    gap: 4px;
  }
  label {
    color: #94a3b8;
    font-size: 12px;
  }
  .row {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .row select {
    flex: 1;
    min-width: 0;
  }
  .star {
    flex: none;
    width: 26px;
    height: 26px;
  }
  .star svg {
    width: 16px;
    height: 16px;
    color: #64748b;
  }
  .star.on svg {
    color: #fbbf24;
    fill: #fbbf24;
  }
  select {
    width: 100%;
    padding: 4px;
    background: #1f2a3a;
    color: #e2e8f0;
    border: 1px solid #2a3a4f;
    border-radius: 6px;
  }
  .wide {
    width: 100%;
    height: 28px;
    font: inherit;
  }
  .quit {
    color: #f8a5b4;
  }
  .notice {
    display: grid;
    gap: 6px;
    padding: 8px;
    border: 1px solid #b45309;
    border-radius: 8px;
    background: #2a1f0e;
    color: #fde68a;
    font-size: 12px;
  }
  .propose {
    display: grid;
    gap: 6px;
    padding: 8px;
    border: 1px solid #0f766e;
    border-radius: 8px;
    background: #0d2422;
    color: #ccfbf1;
    font-size: 12px;
  }
  .propose button {
    width: auto;
    height: 24px;
    padding: 0 10px;
    font: inherit;
    color: #ccfbf1;
    background: #123532;
  }
  .propose button.go {
    background: #0f766e;
  }
  .propose .actions,
  .notice .actions {
    display: flex;
    gap: 6px;
  }
  .notice button {
    width: auto;
    height: 24px;
    padding: 0 10px;
    font: inherit;
    color: #fde68a;
    background: #3a2a10;
  }
  .error {
    margin: 0;
    color: #f43f5e;
    font-size: 12px;
  }
</style>
