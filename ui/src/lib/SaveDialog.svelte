<script lang="ts">
  import type { Doc } from "./doc.svelte";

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

<div class="scrim">
  <div class="card" role="alertdialog" tabindex="-1" aria-modal="true" aria-labelledby="save-title" bind:this={dialog} onkeydown={keys}>
    <h2 id="save-title">{one ? `Enregistrer « ${docs[0].title} » ?` : `Enregistrer ces ${docs.length} projets ?`}</h2>
    <p class="muted">
      {quitting ? "Vous allez quitter PanoCraft." : "Vous allez fermer cet onglet."}
      Sans enregistrement, {one ? "ce panorama sera perdu" : "ces panoramas seront perdus"} (les photos, vidéos et images déjà exportées ne sont pas touchées).
    </p>
    {#if !one}
      <ul>
        {#each docs as d (d.id)}<li>{d.title}{#if d.busy?.modal}<span class="muted"> · travail en cours</span>{/if}</li>{/each}
      </ul>
    {/if}
    {#if running.length}
      <p class="warn">{running.length === 1 ? `Un travail est en cours${one ? "" : ` dans « ${running[0].title} »`} : il sera interrompu.` : "Les travaux en cours seront interrompus."}</p>
    {/if}
    <div class="row">
      <button class="btn ghost" onclick={onCancel}>Annuler</button>
      <span class="spacer"></span>
      <button class="btn" onclick={onDiscard}>Ne pas enregistrer</button>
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
    animation: fade var(--motion-fast-effects) both;
  }
  .card {
    width: min(520px, 90vw);
    padding: var(--s-5);
    border-radius: var(--r-xl);
    background: var(--surface-container-high);
    box-shadow: 0 16px 48px rgb(0 0 0 / 0.45);
    outline: none;
    animation: pop var(--motion-fast-spatial) both;
  }
  h2 {
    font-size: 19px;
    overflow-wrap: anywhere;
  }
  p {
    margin: var(--s-3) 0 0;
  }
  ul {
    max-height: 30vh;
    overflow: auto;
    margin: var(--s-3) 0 0;
    padding-left: var(--s-5);
  }
  .warn {
    color: var(--tertiary);
  }
  .row {
    display: flex;
    gap: var(--s-2);
    margin-top: var(--s-5);
  }
  .row .btn {
    padding: 0 var(--s-4);
  }
  .spacer {
    flex: 1;
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @keyframes pop {
    from {
      transform: scale(0.95);
    }
  }
</style>
