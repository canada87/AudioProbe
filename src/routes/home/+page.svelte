<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { appLocalDataDir, join } from "@tauri-apps/api/path";
  import { open as pickFolder, ask } from "@tauri-apps/plugin-dialog";
  import * as autostart from "@tauri-apps/plugin-autostart";
  import { openPath, openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
  import { onMount } from "svelte";

  type Participant = { name: string; email: string };
  type Entry = {
    base: string;
    started_at: string | null;
    ended_at: string | null;
    secs: number | null;
    app: string | null;
    title: string;
    tags: string[];
    participants: Participant[];
    saved_to: string | null;
  };
  type Settings = {
    dest_dir: string;
    format: string;
    vault_url: string;
    call_detection: boolean;
    call_apps: string[];
    [k: string]: unknown;
  };
  type Contact = { name: string; email: string | null };

  let tab = $state<"list" | "settings">("list");
  let entries = $state<Entry[]>([]);
  let selected = $state<string | null>(null);
  const sel = $derived(entries.find((e) => e.base === selected));
  let settings = $state<Settings>({ dest_dir: "", format: "mkv", vault_url: "", call_detection: true, call_apps: [] });
  let appsText = $state("");
  // Kept by Windows (Run key), not in settings.json: what is shown is what Windows will do.
  let startWithWindows = $state(false);
  async function toggleAutostart() {
    await run(async () => {
      await (startWithWindows ? autostart.enable() : autostart.disable());
      startWithWindows = await autostart.isEnabled();
    });
  }
  let error = $state("");
  let busy = $state(false);
  let tagDraft = $state("");
  let personDraft = $state("");
  // Suggestions from the vault, kept from the last time it answered.
  let vault = $state<{ tags: string[]; contacts: Contact[] }>(
    JSON.parse(localStorage.getItem("vault-cache") ?? '{"tags":[],"contacts":[]}'),
  );
  let vaultStatus = $state("");

  const two = (n: number) => String(n).padStart(2, "0");
  const duration = (s: number | null) =>
    s == null ? "—" : s >= 3600 ? `${Math.floor(s / 3600)} h ${two(Math.floor(s / 60) % 60)} min` : `${Math.floor(s / 60)} min ${two(Math.floor(s % 60))} s`;
  // "2026-12-19 10-30-00" → a readable local date
  const when = (base: string) => {
    const [d, t] = base.split(" ");
    const date = new Date(`${d}T${t.replaceAll("-", ":")}`);
    return {
      day: date.toLocaleDateString("it-IT", { weekday: "short", day: "numeric", month: "short", year: "numeric" }),
      time: t.slice(0, 5).replace("-", ":"),
    };
  };

  async function run<T>(f: () => Promise<T>): Promise<T | undefined> {
    error = "";
    try {
      return await f();
    } catch (e) {
      error = String(e);
    }
  }

  async function reload() {
    await run(async () => {
      entries = await invoke<Entry[]>("list_recordings");
      if (!sel) selected = entries.find((e) => !e.saved_to)?.base ?? entries[0]?.base ?? null;
    });
  }

  // Edits are kept in the history as they happen, so nothing is lost if the window is closed.
  let timer: ReturnType<typeof setTimeout>;
  function persist() {
    const e = sel;
    if (!e) return;
    clearTimeout(timer);
    timer = setTimeout(() => run(() => invoke("update_recording", { entry: $state.snapshot(e) })), 400);
  }

  function addTag() {
    const t = tagDraft.trim().toLowerCase().replace(/,$/, "").trim(); // the vault keeps tags lowercase
    if (sel && t && !sel.tags.includes(t)) {
      sel.tags.push(t);
      persist();
    }
    tagDraft = "";
  }
  function addPerson() {
    const name = personDraft.trim();
    if (sel && name) {
      const known = vault.contacts.find((c) => c.name.toLowerCase() === name.toLowerCase());
      sel.participants.push({ name: known?.name ?? name, email: known?.email ?? "" });
      persist();
    }
    personDraft = "";
  }

  async function save() {
    if (!sel) return;
    busy = true;
    clearTimeout(timer);
    await run(async () => {
      await invoke("save_recording", { entry: $state.snapshot(sel) });
      await reload();
    });
    busy = false;
  }
  async function discard() {
    if (!sel) return;
    const ok = await ask(`Cancellare la registrazione del ${when(sel.base).day} alle ${when(sel.base).time}? Il file audio va perso.`, {
      title: "Scarta registrazione",
      kind: "warning",
    });
    if (!ok) return;
    const base = sel.base;
    await run(async () => {
      await invoke("discard_recording", { base });
      selected = null;
      await reload();
    });
  }
  async function play(e: Entry) {
    await run(async () => openPath(await join(await appLocalDataDir(), "in-corso", `${e.base}.mkv`)));
  }

  // The overlay saves its own keys (preferred devices): read the file again and change only ours.
  async function saveSettings() {
    await run(async () => {
      const current = await invoke<Settings>("get_settings");
      await invoke("save_settings", {
        settings: {
          ...current,
          dest_dir: settings.dest_dir.trim(),
          format: settings.format,
          vault_url: settings.vault_url.trim(),
          call_detection: settings.call_detection,
          call_apps: appsText.split(",").map((a) => a.trim().toLowerCase()).filter(Boolean),
        },
      });
    });
  }
  async function browse() {
    const dir = await pickFolder({ directory: true, defaultPath: settings.dest_dir || undefined });
    if (typeof dir === "string") {
      settings.dest_dir = dir;
      saveSettings();
    }
  }

  async function loadVault() {
    const url = settings.vault_url.trim().replace(/\/+$/, "");
    if (!url) {
      vaultStatus = "";
      return;
    }
    try {
      const get = async (p: string) => {
        const r = await fetch(url + p, { signal: AbortSignal.timeout(5000) });
        if (!r.ok) throw new Error(`${p}: HTTP ${r.status}`);
        return r.json();
      };
      const [tags, contacts] = await Promise.all([get("/api/tags"), get("/api/contacts")]);
      vault = {
        tags: tags.map((t: { name: string }) => t.name.toLowerCase()),
        contacts: contacts.map((c: Contact) => ({ name: c.name, email: c.email })),
      };
      localStorage.setItem("vault-cache", JSON.stringify(vault));
      vaultStatus = `Collegato: ${vault.tags.length} tag, ${vault.contacts.length} contatti`;
    } catch (e) {
      vaultStatus = `Vault non raggiungibile (${e}); uso i suggerimenti salvati`;
    }
  }

  onMount(() => {
    (async () => {
      settings = await invoke<Settings>("get_settings");
      appsText = settings.call_apps.join(", ");
      startWithWindows = await autostart.isEnabled();
      await reload();
      loadVault();
    })();
    const un = listen("recordings-changed", async () => {
      selected = null; // the one just stopped comes first among those to save
      await reload();
      loadVault();
    });
    return () => un.then((f) => f());
  });
</script>

<datalist id="vault-tags">
  {#each vault.tags as t (t)}<option value={t}></option>{/each}
</datalist>
<datalist id="vault-contacts">
  {#each vault.contacts as c (c.name + c.email)}<option value={c.name}>{c.email ?? ""}</option>{/each}
</datalist>

<header>
  <nav>
    <button class:on={tab === "list"} onclick={() => (tab = "list")}>Registrazioni</button>
    <button class:on={tab === "settings"} onclick={() => (tab = "settings")}>Impostazioni</button>
  </nav>
  {#if !settings.dest_dir}
    <button class="warn" onclick={() => (tab = "settings")}>Scegli la cartella di destinazione</button>
  {/if}
</header>

{#if error}<p class="error" role="alert">{error}</p>{/if}

{#if tab === "list"}
  <main class="split">
    <ul class="list">
      {#each entries as e (e.base)}
        {@const w = when(e.base)}
        <li>
          <button class:active={e.base === selected} onclick={() => (selected = e.base)}>
            <span class="row1">
              <span>{w.day} · {w.time}</span>
              <span class="badge" class:saved={e.saved_to}>{e.saved_to ? "salvata" : "da salvare"}</span>
            </span>
            <span class="title" class:empty={!e.title}>{e.title || "Senza titolo"}</span>
            <span class="meta">{duration(e.secs)}{e.tags.length ? ` · ${e.tags.join(", ")}` : ""}</span>
          </button>
        </li>
      {:else}
        <li class="none">Nessuna registrazione. Si parte dal pulsante rosso della barretta.</li>
      {/each}
    </ul>

    <section class="detail">
      {#if sel}
        {@const w = when(sel.base)}
        {@const locked = !!sel.saved_to}
        <h1>{w.day}, {w.time}</h1>
        <p class="meta">
          Durata {duration(sel.secs)}{sel.app ? ` · call su ${sel.app}` : ""} · file <code>{sel.base}</code>
          {#if !locked}<button class="link" onclick={() => play(sel)}>Riascolta</button>{/if}
        </p>

        <label for="title">Titolo</label>
        <input id="title" bind:value={sel.title} oninput={persist} disabled={locked} placeholder="Es. Sprint review cliente X" />

        <span class="label">Tag</span>
        <div class="chips">
          {#each sel.tags as t, i (t)}
            <span class="chip">{t}
              {#if !locked}<button aria-label="Togli il tag {t}" onclick={() => { sel.tags.splice(i, 1); persist(); }}>×</button>{/if}
            </span>
          {/each}
          {#if !locked}
            <input aria-label="Nuovo tag" list="vault-tags" bind:value={tagDraft} placeholder="aggiungi tag…"
              onkeydown={(e) => { if (e.key === "Enter" || e.key === ",") { e.preventDefault(); addTag(); } }}
              onchange={addTag} />
          {/if}
        </div>

        <span class="label">Partecipanti</span>
        <div class="people">
          {#each sel.participants as p, i (i)}
            <div class="person">
              <input aria-label="Nome" bind:value={p.name} oninput={persist} disabled={locked} placeholder="Nome" />
              <input aria-label="Email" type="email" bind:value={p.email} oninput={persist} disabled={locked} placeholder="email (facoltativa)" />
              {#if !locked}<button aria-label="Togli {p.name}" onclick={() => { sel.participants.splice(i, 1); persist(); }}>×</button>{/if}
            </div>
          {/each}
          {#if !locked}
            <input aria-label="Nuovo partecipante" list="vault-contacts" bind:value={personDraft} placeholder="aggiungi partecipante…"
              onkeydown={(e) => { if (e.key === "Enter") { e.preventDefault(); addPerson(); } }}
              onchange={addPerson} />
          {/if}
        </div>

        <div class="actions">
          {#if locked}
            <p class="meta">Consegnata in <code>{sel.saved_to}</code>. Da qui in poi si modifica nel vault.</p>
            <button onclick={() => revealItemInDir(sel.saved_to!)}>Mostra nella cartella</button>
            {#if settings.vault_url}<button onclick={() => openUrl(settings.vault_url)}>Apri il vault</button>{/if}
          {:else}
            <button class="primary" onclick={save} disabled={busy || !settings.dest_dir}>
              {busy ? "Salvo…" : `Salva in ${settings.format}`}
            </button>
            <button class="danger" onclick={discard} disabled={busy}>Scarta</button>
          {/if}
        </div>
      {:else}
        <p class="none">Seleziona una registrazione.</p>
      {/if}
    </section>
  </main>
{:else}
  <main class="settings">
    <label for="dest">Cartella di destinazione</label>
    <p class="hint">Dove il Salva consegna audio e JSON: la cartella che AudioVault sorveglia (oggi quella dove salva OBS).</p>
    <div class="row">
      <input id="dest" bind:value={settings.dest_dir} onchange={saveSettings} placeholder="es. \\nas\records" />
      <button onclick={browse}>Sfoglia…</button>
    </div>

    <label for="format">Formato</label>
    <select id="format" bind:value={settings.format} onchange={saveSettings}>
      <option value="mkv">mkv</option>
      <option value="mp4">mp4</option>
    </select>

    <label for="vault">URL del vault (facoltativo)</label>
    <p class="hint">Solo per suggerire tag e contatti. Vuoto = AudioProbe lavora da solo.</p>
    <div class="row">
      <input id="vault" bind:value={settings.vault_url} onchange={saveSettings} placeholder="es. http://192.168.1.10:3000" />
      <button onclick={loadVault}>Prova</button>
    </div>
    {#if vaultStatus}<p class="hint">{vaultStatus}</p>{/if}

    <label class="check">
      <input type="checkbox" bind:checked={startWithWindows} onchange={toggleAutostart} />
      Avvia AudioProbe con Windows
    </label>

    <label class="check">
      <input type="checkbox" bind:checked={settings.call_detection} onchange={saveSettings} />
      Riconosci le call e proponi di registrare (e di fermare quando finiscono)
    </label>
    <label for="apps">App da sorvegliare</label>
    <p class="hint">Parti del nome dell'eseguibile, separate da virgole, in ordine di priorità. I browser coprono Meet e le versioni web.</p>
    <input id="apps" bind:value={appsText} onchange={saveSettings} disabled={!settings.call_detection} />
  </main>
{/if}

<style>
  :global(html),
  :global(body) {
    margin: 0;
    height: 100%;
    background: #0f1620;
    font-family: "Segoe UI Variable", "Segoe UI", system-ui, sans-serif;
    font-size: 14px;
    color: #e2e8f0;
  }
  :global(body) {
    display: flex;
    flex-direction: column;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px;
    border-bottom: 1px solid #2a3a4f;
    background: #141c27;
  }
  nav {
    display: flex;
    gap: 4px;
  }
  button {
    font: inherit;
    color: #cbd5e1;
    background: #1f2a3a;
    border: 1px solid #2a3a4f;
    border-radius: 6px;
    padding: 5px 12px;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    background: #26354a;
  }
  button:focus-visible,
  input:focus-visible,
  select:focus-visible {
    outline: 2px solid #2dd4bf;
    outline-offset: 1px;
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  nav button {
    background: transparent;
    border-color: transparent;
  }
  nav button.on {
    background: #1f2a3a;
    border-color: #2a3a4f;
    color: #2dd4bf;
  }
  .warn {
    color: #fde68a;
    border-color: #b45309;
    background: #2a1f0e;
  }
  .primary {
    background: #0f766e;
    border-color: #14b8a6;
    color: #f0fdfa;
  }
  .primary:hover:not(:disabled) {
    background: #0d9488;
  }
  .danger {
    color: #f8a5b4;
  }
  .link {
    background: none;
    border: 0;
    padding: 0 0 0 8px;
    color: #2dd4bf;
    text-decoration: underline;
  }
  .error {
    margin: 8px 12px 0;
    padding: 8px;
    border: 1px solid #9f1239;
    border-radius: 6px;
    background: #2a0f17;
    color: #fecdd3;
  }
  main {
    flex: 1;
    min-height: 0;
  }
  .split {
    display: grid;
    grid-template-columns: minmax(240px, 320px) 1fr;
  }
  .list {
    margin: 0;
    padding: 8px;
    list-style: none;
    overflow-y: auto;
    border-right: 1px solid #2a3a4f;
    display: grid;
    gap: 6px;
    align-content: start;
  }
  .list button {
    width: 100%;
    text-align: left;
    display: grid;
    gap: 3px;
    padding: 8px 10px;
    background: #141c27;
  }
  .list button.active {
    border-color: #2dd4bf;
  }
  .row1 {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
    color: #94a3b8;
  }
  .badge {
    padding: 0 6px;
    border-radius: 9px;
    background: #3a2a10;
    color: #fde68a;
    font-size: 11px;
  }
  .badge.saved {
    background: #123532;
    color: #99f6e4;
  }
  .title {
    font-weight: 600;
  }
  .title.empty {
    color: #64748b;
    font-weight: 400;
    font-style: italic;
  }
  .meta,
  .hint {
    margin: 0;
    font-size: 12px;
    color: #94a3b8;
  }
  .none {
    color: #64748b;
    padding: 12px;
  }
  .detail,
  .settings {
    overflow-y: auto;
    padding: 16px 20px;
    display: grid;
    gap: 8px;
    align-content: start;
  }
  .settings {
    max-width: 640px;
  }
  h1 {
    margin: 0;
    font-size: 18px;
  }
  label,
  .label {
    margin-top: 8px;
    font-size: 12px;
    color: #94a3b8;
  }
  input,
  select {
    font: inherit;
    color: #e2e8f0;
    background: #141c27;
    border: 1px solid #2a3a4f;
    border-radius: 6px;
    padding: 6px 8px;
    min-width: 0;
  }
  .check {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-top: 16px;
    font-size: 14px;
    color: #e2e8f0;
  }
  input:disabled {
    color: #94a3b8;
    background: transparent;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .chips input {
    flex: 1;
    min-width: 140px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 4px 2px 10px;
    border-radius: 12px;
    background: #123532;
    color: #99f6e4;
  }
  .chip button,
  .person button {
    padding: 0 8px;
    background: transparent;
    border: 0;
    color: inherit;
  }
  .people {
    display: grid;
    gap: 6px;
  }
  .person,
  .row {
    display: flex;
    gap: 6px;
  }
  .person input,
  .row input {
    flex: 1;
  }
  .actions {
    margin-top: 16px;
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }
  .actions .meta {
    flex-basis: 100%;
  }
  code {
    font-size: 12px;
    color: #cbd5e1;
  }
</style>
