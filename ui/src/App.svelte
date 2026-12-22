<script lang="ts">
  import { onMount } from "svelte";
  import { api, inTauri, onOpenFiles, onProgress, pickSave, type AppStatus } from "./lib/api";
  import { Doc, type Screen } from "./lib/doc.svelte";
  import Icon from "./lib/Icon.svelte";
  import Home from "./lib/Home.svelte";
  import Sources from "./lib/Sources.svelte";
  import Editor from "./lib/Editor.svelte";
  import Busy from "./lib/Busy.svelte";
  import SaveDialog from "./lib/SaveDialog.svelte";
  import Tabs from "./lib/Tabs.svelte";
  import { drop as slide, fade } from "./lib/motion";
  import { updates } from "./lib/updates.svelte";

  let status = $state<AppStatus | null>(null);
  const first = new Doc();
  let docs = $state.raw<Doc[]>([first]);
  let active = $state.raw<Doc>(first);
  let dragOver = $state(false);
  /** Documents about to be closed, waiting for the user's answer. */
  let asking = $state.raw<{ docs: Doc[]; quitting: boolean } | null>(null);

  // a panorama goes through three screens, reached again with the arrows
  const SCREENS: Screen[] = ["home", "sources", "editor"];
  const NAMES = { home: "Choix des fichiers", sources: "Assemblage", editor: "Panorama" };
  const reachable = (d: Doc, s: Screen) => s === "home" || (s === "sources" ? !!d.sources : !!d.outcome);
  const beside = (d: Doc, by: number) => {
    const s = SCREENS[SCREENS.indexOf(d.screen) + by];
    return s && reachable(d, s) && !d.busy?.modal ? s : null;
  };
  const previous = $derived(beside(active, -1));
  const following = $derived(beside(active, 1));
  const working = $derived(!!active.busy?.modal);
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
    const replace = replacing;
    replacing = false;
    for (const d of list) {
      active = d;
      await d.stop();
      // given up or failed: nothing more is closed
      if (save && d.dirty && !(await saveDoc(d))) return;
      if (!quitting) drop(d);
    }
    replacing = replace;
    if (quitting) await leave();
  }

  /** The newer version, to install on the way out. */
  let replacing = false;
  async function leave() {
    if (!inTauri) return;
    if (replacing) {
      replacing = false;
      try {
        await api.installUpdate();
      } catch (e) {
        // nothing was installed: PanoCraft stays open
        return void (updates.error = String(e));
      }
    }
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    await getCurrentWindow().destroy();
  }
  updates.finish = async () => {
    replacing = true;
    const list = docs.filter(unsaved);
    if (list.length) asking = { docs: list, quitting: true };
    else await leave();
  };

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
    if (e.key === "Escape" && active.exporting) return void (active.exporting = false);
    if (e.key === "Escape" && active.busy?.modal && active.busy.cancellable) return void api.cancel(active.id);
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    const shortcuts: Record<string, () => void> = {
      t: newTab,
      n: newTab,
      w: () => closeTab(active),
      o: chooseProject,
      e: () => { if (active.screen === "editor" && !working) active.exporting = !active.exporting; },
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
    api.status().then((s) => {
      status = s;
      if (s.updates) updates.check(false);
    });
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
            replacing = false;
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

<header class="toolbar">
  <div class="group glass">
    <button class="btn icon plain" disabled={!previous} onclick={() => previous && (active.screen = previous)} title={previous ? `Retour : ${NAMES[previous]}` : "Retour"} aria-label={previous ? `Retour : ${NAMES[previous]}` : "Retour"}><Icon name="back" /></button>
    <button class="btn icon plain" disabled={!following} onclick={() => following && (active.screen = following)} title={following ? `Suite : ${NAMES[following]}` : "Suite"} aria-label={following ? `Suite : ${NAMES[following]}` : "Suite"}><Icon name="forward" /></button>
  </div>
  <Tabs {docs} {active} onSelect={(d) => (active = d)} onClose={closeTab} onNew={newTab} />
  <span class="spacer"></span>
  <div class="group glass">
    <button class="btn icon plain" onclick={chooseProject} title="Ouvrir un projet (Ctrl+O)" aria-label="Ouvrir un projet"><Icon name="folder" /></button>
    <button class="btn icon plain save" onclick={() => saveDoc(active)} disabled={!active.sources || working || (!active.dirty && !!active.path)} title="Enregistrer le projet (Ctrl+S)" aria-label="Enregistrer le projet"><Icon name="save" /></button>
  </div>
  <!-- the one thing to do next, always at the same place -->
  {#if active.screen === "sources" && active.sources}
    <button class="btn primary act go" onclick={() => active.stitch()} disabled={working || active.sources.missing}>{active.outcome ? "Assembler à nouveau" : "Assembler"}</button>
  {:else if active.screen === "editor"}
    <button class="btn act export" class:primary={!active.exporting} class:open={active.exporting} aria-haspopup="dialog" aria-expanded={active.exporting} onclick={() => (active.exporting = !active.exporting)} disabled={working} title="Exporter le panorama (Ctrl+E)">Exporter</button>
  {/if}
</header>

<main>
  {#each docs as d (d.id)}
    <!-- every tab stays in place: coming back to it changes nothing -->
    <section class="pane" class:off={d !== active} inert={d !== active} aria-label={d.title}>
      {#if d.screen === "home"}
        <Home {status} onOpen={open} onOpenProject={chooseProject} />
      {/if}
      {#if d.sources}
        <div class="layer" class:off={d.screen !== "sources"} inert={d.screen !== "sources"}><Sources doc={d} visible={d === active && d.screen === "sources"} /></div>
      {/if}
      {#if d.edit && d.preview && d.outcome}
        {#key d.outcome}
          <div class="layer" class:off={d.screen !== "editor"} inert={d.screen !== "editor"}><Editor doc={d} /></div>
        {/key}
      {/if}
      {#if d.busy?.modal}
        <Busy busy={d.busy} onCancel={() => api.cancel(d.id)} />
      {/if}
      {#if d.error}
        <div class="notice" transition:slide>
          <div class="error" role="alert">
            <Icon name="warn" />
            <span>{d.error}</span>
            <button class="btn icon plain" onclick={() => (d.error = null)} title="Fermer" aria-label="Fermer"><Icon name="close" size={16} /></button>
          </div>
        </div>
      {/if}
    </section>
  {/each}
</main>

{#if dragOver}
  <div class="dropping" transition:fade><span>{active.screen === "home" ? "Déposez pour ouvrir" : "Déposez pour ouvrir dans un nouvel onglet"}</span></div>
{/if}

{#if asking}
  <SaveDialog docs={asking.docs} quitting={asking.quitting} onSave={() => finish(true)} onDiscard={() => finish(false)} onCancel={() => { asking = null; replacing = false; }} />
{/if}

<style>
  main {
    position: relative;
    height: 100%;
    overflow: hidden;
  }
  .pane,
  .layer {
    position: absolute;
    inset: 0;
  }
  .layer {
    background: var(--stage);
    animation: page var(--motion-default-effects) backwards;
  }
  /* kept laid out (sizes stay known), but neither painted nor reachable */
  .off {
    visibility: hidden;
    animation: none;
  }
  .toolbar {
    position: fixed;
    inset: 0 0 auto;
    display: flex;
    align-items: center;
    gap: var(--s-2);
    height: var(--bar);
    padding: 0 var(--s-4);
    z-index: 30;
    pointer-events: none;
  }
  .toolbar > :global(*) {
    pointer-events: auto;
  }
  .group {
    display: flex;
    flex-shrink: 0;
    height: 40px;
    padding: 3px;
    border-radius: var(--r-pill);
  }
  .toolbar .spacer {
    flex: 1;
    pointer-events: none;
  }
  .act {
    min-height: 40px;
    padding: 0 20px;
    box-shadow: var(--float);
  }
  .act:disabled {
    opacity: 1;
    background: var(--glass-solid);
    color: var(--text-2);
  }
  .act.open {
    background: var(--glass-solid);
  }
  .notice {
    position: absolute;
    inset: calc(var(--bar) + 4px) var(--s-4) auto;
    display: grid;
    justify-items: center;
    pointer-events: none;
    z-index: 25;
  }
  .error {
    display: flex;
    align-items: flex-start;
    gap: var(--s-3);
    width: max-content;
    max-width: min(720px, 100%);
    max-height: 60vh;
    overflow: auto;
    padding: var(--s-3) var(--s-3) var(--s-3) var(--s-4);
    border-radius: var(--r-panel);
    background: var(--danger-fill);
    color: var(--danger);
    box-shadow: 0 0 0 1px var(--glass-edge), var(--float);
    white-space: pre-line;
    overflow-wrap: anywhere;
    user-select: text;
    pointer-events: auto;
  }
  .error span {
    padding: 1px 0;
  }
  .error .btn {
    margin: -6px -4px -6px 0;
    color: inherit;
  }
  .dropping {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--veil);
    box-shadow: inset 0 0 0 3px var(--accent);
    pointer-events: none;
    z-index: 35;
  }
  .dropping span {
    padding: var(--s-3) var(--s-5);
    border-radius: var(--r-pill);
    background: var(--accent);
    color: var(--on-accent);
    font-size: 15px;
    font-weight: 600;
  }
</style>
