<script lang="ts">
  import type { Doc } from "./doc.svelte";
  import Icon from "./Icon.svelte";

  let { docs, active, onSelect, onClose, onNew }: { docs: Doc[]; active: Doc; onSelect: (d: Doc) => void; onClose: (d: Doc) => void; onNew: () => void } = $props();

  function keys(e: KeyboardEvent, i: number) {
    const to = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? docs.length - 1 : -1;
    if (to < 0 || to >= docs.length) return;
    e.preventDefault();
    onSelect(docs[to]);
    (e.currentTarget as HTMLElement).closest("[role=tablist]")?.querySelectorAll<HTMLElement>("[role=tab]")[to]?.focus();
  }
</script>

<div class="bar glass">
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
            <span class="pct num">{Math.round(d.busy.progress * 100)} %</span>
          {:else if d.error}
            <span class="alert" title="Une erreur s'est produite"><Icon name="warn" size={14} /></span>
          {:else if d.dirty}
            <span class="dot" title="Modifications non enregistrées"></span>
          {/if}
        </button>
        <button class="close" onclick={() => onClose(d)} title="Fermer l'onglet (Ctrl+W)" aria-label="Fermer {d.title}"><Icon name="close" size={14} /></button>
        {#if d.busy}<span class="run"><i style:transform="scaleX({Math.max(0.03, d.busy.progress)})"></i></span>{/if}
      </div>
    {/each}
  </div>
  <button class="new" onclick={onNew} title="Nouvel onglet (Ctrl+T)" aria-label="Nouvel onglet"><Icon name="plus" /></button>
</div>

<style>
  .bar {
    display: flex;
    align-items: center;
    min-width: 0;
    height: 40px;
    padding: 3px;
    border-radius: var(--r-pill);
  }
  .list {
    display: flex;
    gap: 2px;
    min-width: 0;
  }
  .tab {
    position: relative;
    display: flex;
    align-items: center;
    width: 200px;
    min-width: 64px;
    height: 32px;
    border-radius: var(--r-pill);
    color: var(--text-2);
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
    background: var(--fill);
  }
  .tab.on {
    background: var(--fill-hover);
    color: var(--text);
  }
  .name {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0 0 0 14px;
    border: 0;
    border-radius: var(--r-pill);
    background: none;
    font-weight: 600;
    text-align: left;
  }
  .text {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pct {
    font-size: 11px;
  }
  .dot {
    flex-shrink: 0;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: currentColor;
  }
  .alert {
    color: var(--danger);
  }
  .close,
  .new {
    display: grid;
    place-items: center;
    flex-shrink: 0;
    width: 24px;
    height: 24px;
    margin: 0 5px 0 4px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: none;
    color: inherit;
    transition:
      background-color var(--motion-default-effects),
      opacity var(--motion-default-effects),
      transform var(--motion-fast-spatial);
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
    width: 32px;
    height: 32px;
    margin: 0 0 0 2px;
  }
  .close:hover,
  .new:hover {
    background: var(--fill-hover);
    color: var(--text);
  }
  .close:active,
  .new:active {
    transform: scale(0.94);
  }
  .run {
    position: absolute;
    inset: auto 14px 2px;
    height: 2px;
    border-radius: 1px;
    overflow: hidden;
    pointer-events: none;
  }
  .run i {
    display: block;
    height: 100%;
    background: var(--accent-text);
    transform-origin: left;
    transition: transform var(--motion-default-effects);
  }
</style>
