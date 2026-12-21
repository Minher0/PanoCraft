<script lang="ts">
  import { onMount } from "svelte";
  import { api, inTauri, isCancelled, onProgress, type AppStatus, type SourceSummary, type StitchOutcome, type StitchSettings } from "./lib/api";
  import Home from "./lib/Home.svelte";
  import Sources from "./lib/Sources.svelte";
  import Editor from "./lib/Editor.svelte";
  import Busy from "./lib/Busy.svelte";
  import type { BusyState, Runner } from "./lib/types";

  let status = $state<AppStatus | null>(null);
  let screen = $state<"home" | "sources" | "editor">("home");
  let sources = $state<SourceSummary | null>(null);
  let outcome = $state<StitchOutcome | null>(null);
  let busy = $state<BusyState | null>(null);
  let error = $state<string | null>(null);
  let dragOver = $state(false);
  const baseName = $derived((sources?.files[0] ?? "panorama").split(/[\\/]/).pop()!.replace(/\.[^.]+$/, ""));

  /** Runs a backend job with progress UI. Modal jobs cover the window; others show inline. */
  const run: Runner = async (label, f, opts = {}) => {
    busy = { label, progress: 0, modal: opts.modal ?? true, cancellable: opts.cancellable ?? true };
    error = null;
    try {
      return await f();
    } catch (e) {
      if (!isCancelled(e)) error = String(e);
      return undefined;
    } finally {
      busy = null;
    }
  };

  async function open(paths: string[]) {
    if (busy) return;
    const s = await run("Lecture des fichiers…", () => api.openSources(paths), { cancellable: false });
    if (s) {
      sources = s;
      outcome = null;
      screen = "sources";
    }
  }

  async function stitch(settings: StitchSettings) {
    const o = await run("Préparation…", () => api.stitch(settings));
    if (o) {
      outcome = o;
      screen = "editor";
    }
  }

  function restart() {
    screen = "home";
    sources = null;
    outcome = null;
    error = null;
  }

  onMount(() => {
    let stop: (() => void)[] = [];
    // automation hook (end-to-end tests drive the real app through WebDriver)
    (window as unknown as { __panocraftOpen: typeof open }).__panocraftOpen = open;
    api.status().then((s) => (status = s));
    onProgress((e) => {
      if (busy) busy = { ...busy, label: e.label, progress: e.progress };
    }).then((u) => stop.push(u));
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
    }
    const keys = (e: KeyboardEvent) => {
      if (e.key === "Escape" && busy?.cancellable) api.cancel();
    };
    window.addEventListener("keydown", keys);
    return () => {
      stop.forEach((u) => u());
      window.removeEventListener("keydown", keys);
    };
  });
</script>

<div class="shell" class:drag={dragOver}>
  <header>
    <button class="brand" onclick={restart} title="Nouveau panorama" disabled={!!busy?.modal}>
      <svg class="logo" viewBox="20 22 216 208" aria-hidden="true"><path d="M40 72 H62.67 A16 16 0 0 1 78.67 88 V110 A16 16 0 0 1 62.67 126 H40 A16 16 0 0 1 24 110 V88 A16 16 0 0 1 40 72 Z M40 154 H62.67 A16 16 0 0 1 78.67 170 V182 A16 16 0 0 1 62.67 198 H40 A16 16 0 0 1 24 182 V170 A16 16 0 0 1 40 154 Z M116.67 26 H139.33 A16 16 0 0 1 155.33 42 V110 A16 16 0 0 1 139.33 126 H116.67 A16 16 0 0 1 100.67 110 V42 A16 16 0 0 1 116.67 26 Z M116.67 154 H139.33 A16 16 0 0 1 155.33 170 V210 A16 16 0 0 1 139.33 226 H116.67 A16 16 0 0 1 100.67 210 V170 A16 16 0 0 1 116.67 154 Z M193.33 52 H216 A16 16 0 0 1 232 68 V110 A16 16 0 0 1 216 126 H193.33 A16 16 0 0 1 177.33 110 V68 A16 16 0 0 1 193.33 52 Z M193.33 154 H216 A16 16 0 0 1 232 170 V170 A16 16 0 0 1 216 186 H193.33 A16 16 0 0 1 177.33 170 V170 A16 16 0 0 1 193.33 154 Z"/></svg>
      <span>PanoCraft</span>
    </button>
    <nav class="steps" aria-label="Étapes">
      {#each [["home", "Importer"], ["sources", "Assembler"], ["editor", "Ajuster & exporter"]] as [id, name], i}
        <span class="step" class:current={screen === id} class:done={["home", "sources", "editor"].indexOf(screen) > i}>{name}</span>
      {/each}
    </nav>
    <div class="spacer"></div>
    {#if screen !== "home"}
      <button class="btn ghost" onclick={restart} disabled={!!busy?.modal}>Nouveau</button>
    {/if}
  </header>

  <main>
    {#if screen === "home"}
      <Home {status} {dragOver} onOpen={open} />
    {:else if screen === "sources" && sources}
      <Sources {sources} onStitch={stitch} onBack={restart} />
    {:else if screen === "editor" && outcome}
      <Editor {outcome} {status} {run} {busy} baseName={baseName} onStatus={(s) => (status = s)} />
    {/if}
  </main>

  {#if error}
    <div class="error" role="alert">
      <span>{error}</span>
      <button class="btn ghost" onclick={() => (error = null)}>Fermer</button>
    </div>
  {/if}

  {#if busy?.modal}
    <Busy {busy} onCancel={() => api.cancel()} />
  {/if}
</div>

<style>
  .shell {
    display: grid;
    grid-template-rows: 56px 1fr;
    height: 100%;
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s-5);
    padding: 0 var(--s-4);
    border-bottom: 1px solid var(--outline-variant);
    background: var(--surface-dim);
  }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    border: 0;
    background: none;
    font-family: var(--font-display);
    font-size: 16px;
    font-weight: 700;
    cursor: pointer;
    padding: 6px 8px;
    border-radius: var(--r-s);
  }
  .brand:hover {
    background: var(--state-hover);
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
    font-size: 13px;
    font-weight: 600;
  }
  .step {
    padding: 6px 12px;
    border-radius: var(--r-pill);
    color: var(--on-surface-variant);
    opacity: 0.55;
    transition:
      background-color var(--motion-default-effects),
      opacity var(--motion-default-effects);
  }
  .step.done {
    opacity: 0.85;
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
  .error {
    position: fixed;
    left: 50%;
    bottom: var(--s-5);
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: var(--s-4);
    max-width: min(720px, 90vw);
    padding: var(--s-3) var(--s-3) var(--s-3) var(--s-5);
    border-radius: var(--r-l);
    background: var(--error-container);
    color: var(--error);
    white-space: pre-line;
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.4);
    animation: rise var(--motion-default-spatial) both;
    z-index: 30;
  }
  @keyframes rise {
    from {
      transform: translate(-50%, 24px);
      opacity: 0;
    }
  }
  @media (max-width: 1000px) {
    .steps {
      display: none;
    }
  }
</style>
