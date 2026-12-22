<script lang="ts">
  // PanoCraft on a phone: one panorama at a time, taken from a library that
  // keeps them by itself. The screens are those of the computer (Sources,
  // Editor); only what surrounds them differs.
  import { onMount } from "svelte";
  import { api, inTauri, onProgress, phoneApi, type AppStatus, type SavedProject } from "./lib/api";
  import { Doc } from "./lib/doc.svelte";
  import Busy from "./lib/Busy.svelte";
  import Editor from "./lib/Editor.svelte";
  import Icon from "./lib/Icon.svelte";
  import Library from "./lib/Library.svelte";
  import Sheet from "./lib/Sheet.svelte";
  import Sources from "./lib/Sources.svelte";
  import { drop as slide } from "./lib/motion";
  import { updates } from "./lib/updates.svelte";

  let status = $state<AppStatus | null>(null);
  let doc = $state.raw<Doc | null>(null);
  let projects = $state.raw<SavedProject[] | null>(null);
  let choosing = $state(false);
  let more = $state(false);
  let picking = $state(false);
  let trouble = $state<string | null>(null);

  const refresh = async () => (projects = await phoneApi.projects());
  const working = $derived(!!doc?.busy?.modal);

  // --- files -------------------------------------------------------------------
  async function pick(kind: "photos" | "video" | "project") {
    if (picking) return;
    choosing = false;
    picking = true;
    trouble = null;
    try {
      const files = await phoneApi.pick(kind);
      if (files.length) await start(kind === "project" || files[0].endsWith(".panocraft"), files);
    } catch (e) {
      trouble = String(e);
    } finally {
      picking = false;
    }
  }
  async function start(project: boolean, files: string[]) {
    const d = new Doc();
    doc = d;
    const ok = project ? await d.openProject(files[0]) : await d.openSources(files);
    if (!ok) {
      trouble = d.error;
      api.closeDoc(d.id);
      if (doc === d) doc = null;
    } else if (project && !projects?.some((p) => p.path === files[0])) {
      // chosen from elsewhere: it joins the library
      d.path = null;
      await keep(d);
    }
  }

  /** Nothing to think about: what is assembled is in the library. */
  async function keep(d: Doc) {
    if (!d.outcome || !d.dirty && d.path || d.busy) return;
    await d.save(d.path ?? (await phoneApi.projectPath(d.baseName)), true);
  }
  async function assemble() {
    if (!doc) return;
    const d = doc;
    await d.stitch();
    if (d.outcome && !d.error) await keep(d);
  }

  // --- going back ----------------------------------------------------------------
  async function back() {
    if (more) return void (more = false);
    if (choosing) return void (choosing = false);
    if (!doc) return void phoneApi.leave();
    // the work goes on without the application in front
    if (doc.busy?.modal) return void phoneApi.leave();
    if (doc.exporting) return void (doc.exporting = false);
    if (doc.screen === "sources" && doc.outcome) return void (doc.screen = "editor");
    const d = doc;
    await keep(d);
    // could not be kept (no room left…): it stays here rather than be lost
    if (d.error) return;
    api.closeDoc(d.id);
    doc = null;
    refresh();
  }

  onMount(() => {
    const stop: (() => void)[] = [];
    // automation hook (tests drive the application in an emulator)
    Object.assign(window, { __panocraftOpen: (files: string[]) => start(files[0].endsWith(".panocraft"), files), __panocraftBack: back });
    api.status().then((s) => {
      status = s;
      if (s.updates) updates.check(false);
    });
    refresh();
    onProgress((e) => (doc?.id === e.doc ? doc.hear(e) : undefined)).then((u) => stop.push(u));
    if (inTauri) import("@tauri-apps/api/app").then(({ onBackButtonPress }) => onBackButtonPress(back).then((l) => stop.push(() => l.unregister())));
    const away = () => document.visibilityState === "hidden" && doc && void keep(doc);
    document.addEventListener("visibilitychange", away);
    return () => {
      stop.forEach((u) => u());
      document.removeEventListener("visibilitychange", away);
    };
  });
</script>

{#if !doc}
  <Library {projects} {status} {picking} onopen={(p) => start(true, [p.path])} onnew={() => (choosing = true)} onchange={refresh} />
{:else}
  {@const d = doc}
  <main>
    {#if d.sources}
      <div class="layer" class:off={d.screen !== "sources"} inert={d.screen !== "sources"}><Sources doc={d} visible={d.screen === "sources"} onassemble={assemble} /></div>
    {/if}
    {#if d.edit && d.preview && d.outcome}
      {#key d.outcome}
        <div class="layer" class:off={d.screen !== "editor"} inert={d.screen !== "editor"}><Editor doc={d} /></div>
      {/key}
    {/if}
    {#if d.busy?.modal}
      <Busy busy={d.busy} onCancel={() => api.cancel(d.id)} />
    {/if}
  </main>
  <header>
    <button class="btn icon round glass" onclick={back} aria-label={working ? "Laisser travailler en arrière-plan" : "Retour"}><Icon name="back" size={22} /></button>
    <h1>{d.sources ? d.title : ""}</h1>
    {#if d.screen === "editor" && !working}
      <button class="btn icon round glass" onclick={() => (more = true)} aria-label="Autres actions" aria-haspopup="dialog"><Icon name="more" size={22} /></button>
      <button class="btn primary act export" onclick={() => (d.exporting = !d.exporting)} aria-haspopup="dialog" aria-expanded={d.exporting}>Exporter</button>
    {/if}
  </header>
{/if}

{#if trouble ?? doc?.error}
  <div class="notice" transition:slide>
    <div class="error" role="alert">
      <Icon name="warn" size={20} />
      <span>{trouble ?? doc?.error}</span>
      <button class="btn icon plain" onclick={() => { trouble = null; if (doc) doc.error = null; }} aria-label="Fermer"><Icon name="close" /></button>
    </div>
  </div>
{/if}

{#if choosing}
  <Sheet label="Nouveau panorama" onclose={() => (choosing = false)}>
    <div class="menu">
      <button onclick={() => pick("photos")}><Icon name="photos" size={24} /><span><strong>Photos</strong><small>Prises en tournant sur vous-même</small></span></button>
      <button onclick={() => pick("video")}><Icon name="video" size={24} /><span><strong>Vidéo</strong><small>Un balayage lent, au téléphone ou au drone</small></span></button>
      <button onclick={() => pick("project")}><Icon name="folder" size={24} /><span><strong>Projet PanoCraft</strong><small>Un fichier .panocraft fait sur ordinateur</small></span></button>
    </div>
  </Sheet>
{/if}
{#if more && doc}
  {@const d = doc}
  <Sheet label="Autres actions" onclose={() => (more = false)}>
    <div class="menu">
      <button onclick={() => { more = false; d.screen = "sources"; }}><Icon name={d.sources?.kind === "video" ? "video" : "photos"} size={24} /><span><strong>Modifier l'assemblage</strong><small>Objectif{d.sources?.kind === "video" ? ", début et fin de la vidéo" : ""}</small></span></button>
      <button disabled={!d.path} onclick={async () => { more = false; await keep(d); if (d.path) await phoneApi.show(d.path, true).catch((e) => (d.error = String(e))); }}><Icon name="share" size={24} /><span><strong>Partager le projet</strong><small>Pour continuer sur un autre appareil</small></span></button>
    </div>
  </Sheet>
{/if}

<style>
  main {
    position: relative;
    height: 100%;
    overflow: hidden;
  }
  .layer {
    position: absolute;
    inset: 0;
    background: var(--stage);
    animation: page var(--motion-default-effects) backwards;
  }
  .off {
    visibility: hidden;
    animation: none;
  }
  header {
    position: fixed;
    inset: 0 0 auto;
    display: flex;
    align-items: center;
    gap: var(--s-2);
    height: var(--bar);
    padding: var(--safe-top) max(12px, var(--safe-right)) 0 max(12px, var(--safe-left));
    z-index: 30;
    pointer-events: none;
  }
  header .btn {
    pointer-events: auto;
  }
  header h1 {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 17px;
    font-weight: 600;
  }
  .round {
    border-radius: 50%;
  }
  .act {
    box-shadow: var(--float);
  }
  .notice {
    position: fixed;
    inset: calc(var(--bar) + 4px) 12px auto;
    z-index: 45;
  }
  .error {
    display: flex;
    align-items: flex-start;
    gap: var(--s-3);
    max-height: 50vh;
    overflow: auto;
    padding: var(--s-3) var(--s-3) var(--s-3) var(--s-4);
    border-radius: var(--r-panel);
    background: var(--danger-fill);
    color: var(--danger);
    box-shadow: 0 0 0 1px var(--glass-edge), var(--float);
    white-space: pre-line;
    overflow-wrap: anywhere;
    user-select: text;
  }
  .error span {
    flex: 1;
  }
  .error .btn {
    margin: -10px -6px -10px 0;
    color: inherit;
  }
  .menu {
    display: grid;
    margin: 0 -8px;
  }
  .menu button {
    display: flex;
    align-items: center;
    gap: var(--s-4);
    min-height: 64px;
    padding: 0 var(--s-3);
    border: 0;
    border-radius: 14px;
    background: none;
    text-align: left;
    transition: background-color var(--motion-default-effects);
  }
  .menu button:active {
    background: var(--fill);
  }
  .menu button:disabled {
    opacity: 0.4;
  }
  .menu span {
    display: grid;
  }
  .menu strong {
    font-size: 16px;
    font-weight: 600;
  }
  .menu small {
    color: var(--text-2);
    font-size: 13px;
  }
</style>
