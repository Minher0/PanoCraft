<script lang="ts">
  import { onMount } from "svelte";
  import { api, inTauri, onOpenFiles, onProgress, pickSave, type AppStatus } from "./lib/api";
  import { Doc, type Screen } from "./lib/doc.svelte";
  import Home from "./lib/Home.svelte";
  import Sources from "./lib/Sources.svelte";
  import Editor from "./lib/Editor.svelte";
  import Busy from "./lib/Busy.svelte";
  import SaveDialog from "./lib/SaveDialog.svelte";
  import Tabs from "./lib/Tabs.svelte";

  let status = $state<AppStatus | null>(null);
  const first = new Doc();
  let docs = $state.raw<Doc[]>([first]);
  let active = $state.raw<Doc>(first);
  let dragOver = $state(false);
  /** Documents about to be closed, waiting for the user's answer. */
  let asking = $state.raw<{ docs: Doc[]; quitting: boolean } | null>(null);

  const STEPS: [Screen, string][] = [["home", "Importer"], ["sources", "Assembler"], ["editor", "Ajuster & exporter"]];
  const reachable = (d: Doc, s: Screen) => s === "home" || (s === "sources" ? !!d.sources : !!d.outcome);
  const isProject = (p: string) => /\.panocraft$/i.test(p);

  // --- tabs --------------------------------------------------------------------
  function add(): Doc {
    const d = new Doc();
    docs = [...docs, d];
    active = d;
    return d;
  }
  function newTab() {
    // an empty tab is as good as a new one
    const blank = docs.find((d) => !d.sources && !d.busy);
    if (blank) active = blank;
    else add();
  }
  function drop(d: Doc) {
    api.closeDoc(d.id);
    const i = docs.indexOf(d);
    const left = docs.filter((x) => x !== d);
    docs = left.length ? left : [new Doc()];
    if (active === d) active = docs[Math.min(i, docs.length - 1)];
  }
  const unsaved = (d: Doc) => !!d.sources && (d.dirty || !!d.busy?.modal);

  function closeTab(d: Doc) {
    if (asking) return;
    if (unsaved(d)) {
      active = d;
      asking = { docs: [d], quitting: false };
    } else if (docs.length > 1 || d.sources) drop(d);
  }

  /** The user's answer about closing `asking`. */
  async function finish(save: boolean) {
    const { docs: list, quitting } = asking!;
    asking = null;
    for (const d of list) {
      active = d;
      await d.stop();
      // given up or failed: nothing more is closed
      if (save && d.dirty && !(await saveDoc(d))) return;
      if (!quitting) drop(d);
    }
    if (quitting && inTauri) {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().destroy();
    }
  }

  // --- files -------------------------------------------------------------------
  /** Projects each in their tab, photos and videos together in one. */
  async function open(paths: string[]) {
    if (asking) return;
    const here = () => (active.screen === "home" && !active.busy ? active : add());
    const media = paths.filter((p) => !isProject(p));
    for (const p of paths.filter(isProject)) {
      const already = docs.find((d) => d.path === p);
      if (already) active = already;
      else await (active.sources ? add() : here()).openProject(p);
    }
    if (media.length || !paths.length) await here().openSources(media);
  }

  async function chooseProject() {
    if (!inTauri) return open(["C:/demo/plage.panocraft"]);
    const { open: pick } = await import("@tauri-apps/plugin-dialog");
    const r = await pick({ multiple: true, title: "Ouvrir un projet", filters: [{ name: "Projets PanoCraft", extensions: ["panocraft"] }] });
    if (r) open(r);
  }

  async function saveDoc(d: Doc, elsewhere = false): Promise<boolean> {
    if (!d.sources || d.busy?.modal) return false;
    const path = (!elsewhere && d.path) || (await pickSave("Enregistrer le projet", `${d.baseName}.panocraft`, "Projet PanoCraft", "panocraft"));
    return path ? d.save(path) : false;
  }

  // --- window ------------------------------------------------------------------
  $effect(() => {
    const title = active.sources ? `${active.dirty ? "• " : ""}${active.title} – PanoCraft` : "PanoCraft";
    document.title = title;
    if (inTauri) import("@tauri-apps/api/window").then(({ getCurrentWindow }) => getCurrentWindow().setTitle(title));
  });
  // progress on the taskbar button: visible from another window
  const long = $derived(docs.map((d) => d.busy).find((b) => b?.modal && b.steps.length));
  const taskbar = $derived(long ? Math.round(long.progress * 100) : null);
  $effect(() => {
    const progress = taskbar;
    if (inTauri)
      import("@tauri-apps/api/window").then(({ getCurrentWindow, ProgressBarStatus }) =>
        getCurrentWindow().setProgressBar(progress === null ? { status: ProgressBarStatus.None } : { status: ProgressBarStatus.Normal, progress }).catch(() => {}),
      );
  });

  function keys(e: KeyboardEvent) {
    const key = e.key.toLowerCase();
    // reloading the page would lose every tab
    if (e.key === "F5" || (e.ctrlKey && key === "r")) return e.preventDefault();
    if (asking) return;
    if (e.key === "Escape" && active.busy?.modal && active.busy.cancellable) return void api.cancel(active.id);
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    const shortcuts: Record<string, () => void> = {
      t: newTab,
      n: newTab,
      w: () => closeTab(active),
      o: chooseProject,
      s: () => void saveDoc(active, e.shiftKey),
      tab: () => (active = docs[(docs.indexOf(active) + (e.shiftKey ? docs.length - 1 : 1)) % docs.length]),
    };
    const f = shortcuts[key];
    if (f) {
      e.preventDefault();
      f();
    }
  }

  onMount(() => {
    let stop: (() => void)[] = [];
    // automation hook (end-to-end tests drive the real app through WebDriver)
    (window as unknown as { __panocraftOpen: typeof open }).__panocraftOpen = open;
    api.status().then((s) => (status = s));
    onProgress((e) => docs.find((d) => d.id === e.doc)?.hear(e)).then((u) => stop.push(u));
    onOpenFiles((paths) => paths.length && open(paths)).then((u) => stop.push(u));
    api.givenFiles().then((paths) => {
      if (paths.length) open(paths);
    });
    if (inTauri) {
      import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
        getCurrentWebview()
          .onDragDropEvent((ev) => {
            const p = ev.payload;
            if (p.type === "enter" || p.type === "over") dragOver = true;
            else if (p.type === "leave") dragOver = false;
            else if (p.type === "drop") {
              dragOver = false;
              if (p.paths.length) open(p.paths);
            }
          })
          .then((u) => stop.push(u)),
      );
      import("@tauri-apps/api/window").then(({ getCurrentWindow }) =>
        getCurrentWindow()
          .onCloseRequested((ev) => {
            const list = docs.filter(unsaved);
            if (!list.length) return;
            ev.preventDefault();
            asking = { docs: list, quitting: true };
          })
          .then((u) => stop.push(u)),
      );
    }
    window.addEventListener("keydown", keys);
    return () => {
      stop.forEach((u) => u());
      window.removeEventListener("keydown", keys);
    };
  });
</script>

<div class="shell">
  <header>
    <div class="top">
      <div class="brand">
        <svg class="logo" viewBox="20 22 216 208" aria-hidden="true"><path d="M40 72 H62.67 A16 16 0 0 1 78.67 88 V110 A16 16 0 0 1 62.67 126 H40 A16 16 0 0 1 24 110 V88 A16 16 0 0 1 40 72 Z M40 154 H62.67 A16 16 0 0 1 78.67 170 V182 A16 16 0 0 1 62.67 198 H40 A16 16 0 0 1 24 182 V170 A16 16 0 0 1 40 154 Z M116.67 26 H139.33 A16 16 0 0 1 155.33 42 V110 A16 16 0 0 1 139.33 126 H116.67 A16 16 0 0 1 100.67 110 V42 A16 16 0 0 1 116.67 26 Z M116.67 154 H139.33 A16 16 0 0 1 155.33 170 V210 A16 16 0 0 1 139.33 226 H116.67 A16 16 0 0 1 100.67 210 V170 A16 16 0 0 1 116.67 154 Z M193.33 52 H216 A16 16 0 0 1 232 68 V110 A16 16 0 0 1 216 126 H193.33 A16 16 0 0 1 177.33 110 V68 A16 16 0 0 1 193.33 52 Z M193.33 154 H216 A16 16 0 0 1 232 170 V170 A16 16 0 0 1 216 186 H193.33 A16 16 0 0 1 177.33 170 V170 A16 16 0 0 1 193.33 154 Z"/></svg>
        <span>PanoCraft</span>
      </div>
      <Tabs {docs} {active} onSelect={(d) => (active = d)} onClose={closeTab} onNew={newTab} />
    </div>
    <div class="tools">
      <nav class="steps" aria-label="Étapes">
        {#each STEPS as [id, name]}
          <button class="step" class:current={active.screen === id} aria-current={active.screen === id ? "step" : undefined} disabled={!reachable(active, id) || !!active.busy?.modal} onclick={() => (active.screen = id)}>{name}</button>
        {/each}
      </nav>
      <div class="spacer"></div>
      <button class="btn ghost" onclick={chooseProject} title="Ouvrir un projet PanoCraft (Ctrl+O)">Ouvrir…</button>
      <button class="btn" onclick={() => saveDoc(active)} disabled={!active.sources || !!active.busy?.modal || (!active.dirty && !!active.path)} title="Enregistrer le projet (Ctrl+S)">Enregistrer</button>
    </div>
  </header>

  <main>
    {#each docs as d (d.id)}
      <!-- every tab stays in place: coming back to it changes nothing -->
      <section class="pane" class:off={d !== active} inert={d !== active} aria-label={d.title}>
        {#if d.screen === "home"}
          <Home {status} dragOver={dragOver && d === active} onOpen={open} onOpenProject={chooseProject} />
        {/if}
        {#if d.sources}
          <div class="layer" class:off={d.screen !== "sources"}><Sources doc={d} visible={d === active && d.screen === "sources"} /></div>
        {/if}
        {#if d.edit && d.preview && d.outcome}
          {#key d.outcome}
            <div class="layer" class:off={d.screen !== "editor"}><Editor doc={d} {status} onStatus={(s) => (status = s)} /></div>
          {/key}
        {/if}
        {#if d.error}
          <div class="error" role="alert">
            <span>{d.error}</span>
            <button class="btn ghost" onclick={() => (d.error = null)}>Fermer</button>
          </div>
        {/if}
        {#if d.busy?.modal}
          <Busy busy={d.busy} onCancel={() => api.cancel(d.id)} />
        {/if}
      </section>
    {/each}
    {#if dragOver && active.screen !== "home"}
      <div class="dropping"><span>Déposez pour ouvrir dans un nouvel onglet</span></div>
    {/if}
  </main>

  {#if asking}
    <SaveDialog docs={asking.docs} quitting={asking.quitting} onSave={() => finish(true)} onDiscard={() => finish(false)} onCancel={() => (asking = null)} />
  {/if}
</div>

<style>
  .shell {
    display: grid;
    grid-template-rows: auto 1fr;
    height: 100%;
  }
  header {
    border-bottom: 1px solid var(--outline-variant);
    background: var(--surface-dim);
    min-width: 0;
  }
  .top,
  .tools {
    display: flex;
    align-items: center;
    gap: var(--s-4);
    padding: 0 var(--s-4);
    min-width: 0;
  }
  .top {
    height: 48px;
  }
  .tools {
    height: 48px;
    gap: var(--s-2);
    border-top: 1px solid var(--outline-variant);
    background: var(--surface-container-low);
  }
  .tools .btn {
    min-height: 34px;
    padding: 0 var(--s-4);
    font-size: 13px;
  }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    font-family: var(--font-display);
    font-size: 16px;
    font-weight: 700;
    flex-shrink: 0;
  }
  .logo {
    width: 22px;
    height: 22px;
    flex-shrink: 0;
    fill: var(--brand);
  }
  .steps {
    display: flex;
    gap: var(--s-1);
    margin-left: calc(-1 * var(--s-3));
  }
  .step {
    min-height: 34px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--r-pill);
    background: none;
    color: var(--on-surface-variant);
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition:
      background-color var(--motion-default-effects),
      color var(--motion-default-effects),
      opacity var(--motion-default-effects);
  }
  .step:hover {
    background: var(--state-hover);
    color: var(--on-surface);
  }
  .step:disabled {
    opacity: 0.45;
    pointer-events: none;
  }
  .step.current {
    opacity: 1;
    background: var(--primary-container);
    color: var(--on-primary-container);
  }
  .spacer {
    flex: 1;
  }
  main {
    min-height: 0;
    position: relative;
  }
  .pane,
  .layer {
    position: absolute;
    inset: 0;
  }
  /* kept laid out (sizes stay known), but neither painted nor reachable */
  .off {
    visibility: hidden;
  }
  .error {
    position: absolute;
    left: 50%;
    bottom: var(--s-5);
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: var(--s-4);
    width: max-content;
    max-width: min(720px, 90vw);
    max-height: 60%;
    padding: var(--s-3) var(--s-3) var(--s-3) var(--s-5);
    border-radius: var(--r-l);
    background: var(--error-container);
    color: var(--error);
    white-space: pre-line;
    overflow-wrap: anywhere;
    user-select: text;
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.4);
    animation: rise var(--motion-default-spatial) both;
    z-index: 30;
  }
  .dropping {
    position: absolute;
    inset: var(--s-3);
    display: grid;
    place-items: center;
    border: 2px dashed var(--primary);
    border-radius: var(--r-xl);
    background: rgb(36 55 90 / 0.75);
    font-size: 18px;
    font-weight: 600;
    pointer-events: none;
    z-index: 25;
  }
  @keyframes rise {
    from {
      transform: translate(-50%, 24px);
      opacity: 0;
    }
  }
</style>
