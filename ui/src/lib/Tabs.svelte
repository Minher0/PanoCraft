<script lang="ts">
  import type { Doc } from "./doc.svelte";

  let { docs, active, onSelect, onClose, onNew }: { docs: Doc[]; active: Doc; onSelect: (d: Doc) => void; onClose: (d: Doc) => void; onNew: () => void } = $props();

  function keys(e: KeyboardEvent, i: number) {
    const to = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? docs.length - 1 : -1;
    if (to < 0 || to >= docs.length) return;
    e.preventDefault();
    onSelect(docs[to]);
    (e.currentTarget as HTMLElement).closest("[role=tablist]")?.querySelectorAll<HTMLElement>("[role=tab]")[to]?.focus();
  }
</script>

<div class="bar">
  <div class="list" role="tablist" aria-label="Panoramas ouverts">
    {#each docs as d, i (d.id)}
      <div class="tab" class:on={d === active}>
        <button
          class="name"
          role="tab"
          aria-selected={d === active}
          tabindex={d === active ? 0 : -1}
          title={d.path ?? d.title}
          onclick={() => onSelect(d)}
          onauxclick={(e) => { if (e.button === 1) onClose(d); }}
          onkeydown={(e) => keys(e, i)}
        >
          <span class="text">{d.title}</span>
          {#if d.busy}
            <span class="pct">{Math.round(d.busy.progress * 100)} %</span>
          {:else if d.error}
            <span class="alert" title="Une erreur s'est produite">!</span>
          {:else if d.dirty}
            <span class="dot" title="Modifications non enregistrées"></span>
          {/if}
        </button>
        <button class="close" onclick={() => onClose(d)} title="Fermer l'onglet (Ctrl+W)" aria-label="Fermer {d.title}">
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" /></svg>
        </button>
        {#if d.busy}<span class="run" style:transform="scaleX({Math.max(0.03, d.busy.progress)})"></span>{/if}
      </div>
    {/each}
  </div>
  <button class="new" onclick={onNew} title="Nouvel onglet (Ctrl+T)" aria-label="Nouvel onglet">
    <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3v10M3 8h10" /></svg>
  </button>
</div>

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s-1);
    min-width: 0;
    flex: 1;
  }
  .list {
    display: flex;
    gap: var(--s-1);
    min-width: 0;
  }
  .tab {
    position: relative;
    display: flex;
    align-items: center;
    width: 190px;
    min-width: 76px;
    height: 36px;
    border-radius: var(--r-s);
    color: var(--on-surface-variant);
    overflow: hidden;
    transition:
      background-color var(--motion-default-effects),
      color var(--motion-default-effects);
    animation: enter var(--motion-fast-spatial) both;
  }
  @keyframes enter {
    from {
      transform: scale(0.95);
    }
  }
  .tab:hover {
    background: var(--state-hover);
  }
  .tab.on {
    background: var(--surface-container-high);
    color: var(--on-surface);
  }
  .name {
    display: flex;
    align-items: center;
    gap: var(--s-2);
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0 0 0 var(--s-3);
    border: 0;
    border-radius: var(--r-s);
    background: none;
    font-size: 13px;
    font-weight: 600;
    text-align: left;
    cursor: pointer;
  }
  .text {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pct {
    font-size: 11px;
    font-variant-numeric: tabular-nums;
    color: var(--primary);
  }
  .dot {
    flex-shrink: 0;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--brand);
  }
  .alert {
    color: var(--error);
    font-weight: 700;
  }
  .close,
  .new {
    display: grid;
    place-items: center;
    flex-shrink: 0;
    width: 28px;
    height: 28px;
    margin: 0 4px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: none;
    color: inherit;
    cursor: pointer;
    transition:
      background-color var(--motion-default-effects),
      opacity var(--motion-default-effects);
  }
  .close {
    opacity: 0;
  }
  .tab:hover .close,
  .tab.on .close,
  .close:focus-visible {
    opacity: 1;
  }
  .new {
    width: 36px;
    height: 36px;
    margin: 0;
    color: var(--on-surface-variant);
  }
  .close:hover,
  .new:hover {
    background: var(--state-press);
    color: var(--on-surface);
  }
  svg {
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.6;
    stroke-linecap: round;
  }
  .new svg {
    width: 16px;
    height: 16px;
  }
  .run {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 2px;
    background: var(--primary);
    transform-origin: left;
    transition: transform var(--motion-default-effects);
    pointer-events: none;
  }
</style>
