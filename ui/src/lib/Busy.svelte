<script lang="ts">
  import type { BusyState } from "./types";
  let { busy, onCancel }: { busy: BusyState; onCancel: () => void } = $props();
  const pct = $derived(Math.round(Math.min(1, Math.max(0, busy.progress)) * 100));
</script>

<div class="scrim" role="dialog" aria-modal="true" aria-label="Traitement en cours">
  <div class="card">
    <div class="label" aria-live="polite">{busy.label}</div>
    <div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct}>
      <div class="fill" style:transform="scaleX({Math.max(0.02, busy.progress)})"></div>
    </div>
    <div class="row">
      <span class="muted">{pct} %</span>
      {#if busy.cancellable}
        <button class="btn ghost" onclick={onCancel}>Annuler</button>
      {/if}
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
    backdrop-filter: blur(6px);
    z-index: 20;
    animation: fade var(--motion-fast-effects) both;
  }
  .card {
    width: min(440px, 88vw);
    padding: var(--s-5);
    border-radius: var(--r-xl);
    background: var(--surface-container-high);
    box-shadow: 0 16px 48px rgb(0 0 0 / 0.45);
    animation: pop var(--motion-fast-spatial) both;
  }
  .label {
    font-size: 16px;
    font-weight: 600;
    margin-bottom: var(--s-4);
    min-height: 1.45em;
  }
  .bar {
    height: 6px;
    border-radius: var(--r-pill);
    background: var(--surface-container-highest);
    overflow: hidden;
  }
  .fill {
    height: 100%;
    background: var(--primary);
    transform-origin: left;
    transition: transform var(--motion-default-spatial);
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: var(--s-3);
    min-height: 40px;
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
