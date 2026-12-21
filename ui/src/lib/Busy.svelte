<script lang="ts">
  import type { Busy } from "./doc.svelte";
  let { busy, onCancel }: { busy: Busy; onCancel: () => void } = $props();

  // a clock, so that time visibly passes even when the engine has nothing to say
  let now = $state(performance.now());
  $effect(() => {
    const t = setInterval(() => (now = performance.now()), 250);
    return () => clearInterval(t);
  });
  let stopping = $state(false);

  const pct = $derived(Math.round(busy.progress * 100));
  // between two counts the bar creeps towards the next one, at the usual pace,
  // without ever reaching it
  const shown = $derived(busy.progress + (busy.next - busy.progress) * 0.9 * (1 - Math.exp(-Math.max(0, now - busy.heard) / (busy.pace * 1.5))));

  function clock(ms: number) {
    const s = Math.max(0, Math.floor(ms / 1000));
    const mm = Math.floor(s / 60) % 60;
    const h = Math.floor(s / 3600);
    return `${h ? `${h}:${String(mm).padStart(2, "0")}` : mm}:${String(s % 60).padStart(2, "0")}`;
  }
  function about(ms: number) {
    const s = ms / 1000;
    if (s < 10) return "quelques secondes";
    if (s < 55) return `environ ${Math.ceil(s / 10) * 10} s`;
    return `environ ${Math.max(1, Math.round(s / 60))} min`;
  }
  // time left in the count under way, from what was done so far
  const left = $derived.by(() => {
    const spent = busy.heard - busy.counting;
    if (busy.share < 0.08 || spent < 4000) return null;
    return Math.max(0, (spent * (1 - busy.share)) / busy.share - (now - busy.heard));
  });
  const silent = $derived(now - busy.heard > 20000);
</script>

<div class="scrim" role="dialog" aria-modal="true" aria-label="Traitement en cours">
  <div class="card">
    <div class="head">
      <div class="label" aria-live="polite">{stopping ? "Annulation…" : busy.label}</div>
      <div class="pct">{pct} %</div>
    </div>
    <div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct}>
      <div class="fill" style:transform="scaleX({Math.max(0.01, shown)})"></div>
      <div class="sheen decorative"></div>
    </div>
    <div class="line muted">
      <span>{busy.detail || " "}</span>
      <span>{left !== null ? `reste ${about(left)} pour cette étape` : ""}</span>
    </div>

    {#if busy.steps.length}
      <ol>
        {#each busy.steps as s (s.id)}
          <li class={s.state}>
            <span class="mark" aria-hidden="true">
              {#if s.state === "done"}<svg viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-7" /></svg>{/if}
            </span>
            <span class="what">{s.name}</span>
            <span class="time">{s.state === "todo" ? "" : clock(s.ms + (s.state === "now" ? now - busy.heard : 0))}</span>
          </li>
        {/each}
      </ol>
    {/if}

    {#if silent}
      <p class="muted still">Toujours en cours : ce calcul ne donne pas de nouvelles avant d'avoir fini.</p>
    {/if}
    <div class="row">
      <span class="muted">Temps écoulé <span class="num">{clock(now - busy.started)}</span></span>
      {#if busy.cancellable}
        <button class="btn ghost" disabled={stopping} onclick={() => { stopping = true; onCancel(); }}>Annuler</button>
      {/if}
    </div>
  </div>
</div>

<style>
  .scrim {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--scrim);
    backdrop-filter: blur(6px);
    z-index: 20;
    animation: fade var(--motion-fast-effects) both;
  }
  .card {
    width: min(480px, 88vw);
    padding: var(--s-5);
    border-radius: var(--r-xl);
    background: var(--surface-container-high);
    box-shadow: 0 16px 48px rgb(0 0 0 / 0.45);
    animation: pop var(--motion-fast-spatial) both;
  }
  .head {
    display: flex;
    justify-content: space-between;
    gap: var(--s-4);
    margin-bottom: var(--s-3);
    font-size: 16px;
    font-weight: 600;
  }
  .label {
    min-height: 1.45em;
  }
  .pct,
  .time,
  .num,
  .line {
    font-variant-numeric: tabular-nums;
  }
  .pct {
    white-space: nowrap;
  }
  .bar {
    position: relative;
    height: 6px;
    border-radius: var(--r-pill);
    background: var(--surface-container-highest);
    overflow: hidden;
  }
  .fill {
    height: 100%;
    background: var(--primary);
    transform-origin: left;
    transition: transform 300ms linear;
  }
  /* a light passing over the bar: something is going on */
  .sheen {
    position: absolute;
    inset: 0;
    background: linear-gradient(90deg, transparent 35%, rgb(255 255 255 / 0.35) 50%, transparent 65%);
    animation: sheen 2.2s linear infinite;
  }
  @keyframes sheen {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(100%);
    }
  }
  .line {
    display: flex;
    justify-content: space-between;
    gap: var(--s-4);
    margin-top: var(--s-2);
    font-size: 13px;
    min-height: 1.45em;
  }
  ol {
    display: grid;
    gap: var(--s-2);
    margin: var(--s-4) 0 0;
    padding: var(--s-4) 0 0;
    border-top: 1px solid var(--outline-variant);
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 20px 1fr auto;
    align-items: center;
    gap: var(--s-3);
    color: var(--on-surface-variant);
    transition: color var(--motion-default-effects);
  }
  li.now {
    color: var(--on-surface);
    font-weight: 600;
  }
  li.todo {
    opacity: 0.6;
  }
  .time {
    font-size: 12px;
    font-weight: 400;
    color: var(--on-surface-variant);
  }
  .mark {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border: 2px solid var(--outline);
    border-radius: 50%;
  }
  .now .mark {
    border-color: var(--primary);
    background: radial-gradient(circle, var(--primary) 0 3.5px, transparent 4.5px);
  }
  .done .mark {
    border-color: transparent;
    background: var(--primary-container);
    color: var(--on-primary-container);
  }
  .mark svg {
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .still {
    margin: var(--s-4) 0 0;
    font-size: 13px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: var(--s-3);
    min-height: 40px;
    font-size: 13px;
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
