<script lang="ts">
  import type { Doc } from "./doc.svelte";
  import { fade, pop } from "./motion";

  let { docs, quitting, onSave, onDiscard, onCancel }: { docs: Doc[]; quitting: boolean; onSave: () => void; onDiscard: () => void; onCancel: () => void } = $props();

  const one = $derived(docs.length === 1);
  const running = $derived(docs.filter((d) => d.busy?.modal));
  let dialog: HTMLDivElement | undefined = $state();
  $effect(() => {
    const before = document.activeElement as HTMLElement | null;
    dialog?.querySelector<HTMLElement>(".primary")?.focus();
    return () => before?.focus?.();
  });
  function keys(e: KeyboardEvent) {
    if (e.key === "Escape") onCancel();
    if (e.key !== "Tab") return;
    // stay in the dialog
    const b = [...(dialog?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
    const i = b.indexOf(document.activeElement as HTMLButtonElement);
    e.preventDefault();
    b[(i + (e.shiftKey ? b.length - 1 : 1)) % b.length]?.focus();
  }
</script>

<div class="scrim" transition:fade>
  <div class="card" role="alertdialog" tabindex="-1" aria-modal="true" aria-labelledby="save-title" aria-describedby="save-text" bind:this={dialog} onkeydown={keys} transition:pop>
    <h2 id="save-title">{one ? `Enregistrer « ${docs[0].title} » ?` : `Enregistrer ces ${docs.length} projets ?`}</h2>
    <div id="save-text">
      <p>
        {quitting ? "Vous allez quitter PanoCraft." : "Vous allez fermer cet onglet."}
        Sans enregistrement, {one ? "ce panorama sera perdu" : "ces panoramas seront perdus"}. Vos photos, vos vidéos et les images déjà exportées ne sont pas touchées.
      </p>
      {#if !one}
        <ul>
          {#each docs as d (d.id)}<li>{d.title}{#if d.busy?.modal}<span class="quiet"> · travail en cours</span>{/if}</li>{/each}
        </ul>
      {/if}
      {#if running.length}
        <p class="warn">{running.length === 1 ? `Un travail est en cours${one ? "" : ` dans « ${running[0].title} »`} : il sera interrompu.` : "Les travaux en cours seront interrompus."}</p>
      {/if}
    </div>
    <div class="row">
      <button class="btn danger" onclick={onDiscard}>Ne pas enregistrer</button>
      <span class="spacer"></span>
      <button class="btn" onclick={onCancel}>Annuler</button>
      <button class="btn primary" onclick={onSave}>{one ? "Enregistrer" : "Tout enregistrer"}</button>
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--scrim);
    z-index: 40;
  }
  .card {
    width: min(460px, 90vw);
    padding: var(--s-5);
    border-radius: var(--r-sheet);
    background: var(--sheet);
    box-shadow: 0 0 0 1px var(--glass-edge), var(--float);
    outline: none;
  }
  h2 {
    font-size: 17px;
    overflow-wrap: anywhere;
  }
  p {
    margin-top: var(--s-2);
  }
  ul {
    max-height: 30vh;
    overflow: auto;
    margin: var(--s-3) 0 0;
    padding: var(--s-2) var(--s-4);
    border-radius: var(--r-control);
    background: var(--sheet-inset);
    list-style: none;
  }
  li {
    padding: 3px 0;
  }
  .warn {
    color: var(--warn);
  }
  .row {
    display: flex;
    gap: var(--s-2);
    margin-top: var(--s-5);
  }
  .spacer {
    flex: 1;
  }
</style>
