<script lang="ts">
  import type { Busy } from "./doc.svelte";
  import Icon from "./Icon.svelte";
  import { fade, pop } from "./motion";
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

<div class="scrim" role="dialog" aria-modal="true" aria-label="Traitement en cours" transition:fade>
  <div class="card" transition:pop>
    <div class="head">
      <h2 class="label" aria-live="polite">{stopping ? "Annulation…" : busy.label}</h2>
      <span class="pct num">{pct} %</span>
    </div>
    <div class="bar" role="progressbar" aria-label={busy.label} aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct}>
      <div class="full" style:transform="scaleX({Math.max(0.01, shown)})"></div>
      <div class="sheen decorative"></div>
    </div>
    <div class="line quiet num">
      <span>{busy.detail || "\u00a0"}</span>
      <span>{left !== null ? `reste ${about(left)} pour cette étape` : ""}</span>
    </div>

    {#if busy.steps.length}
      <ol>
        {#each busy.steps as s (s.id)}
          <li class={s.state}>
            <span class="mark" aria-hidden="true">{#if s.state === "done"}<Icon name="check" size={16} />{:else}<i></i>{/if}</span>
            <span class="what">{s.name}</span>
            <span class="time num">{s.state === "todo" ? "" : clock(s.ms + (s.state === "now" ? now - busy.heard : 0))}</span>
          </li>
        {/each}
      </ol>
    {/if}

    {#if silent}
      <p class="quiet still">Toujours en cours : ce calcul ne donne pas de nouvelles avant d'avoir fini.</p>
    {/if}
    <div class="row">
      <span class="quiet">Temps écoulé <span class="num">{clock(now - busy.started)}</span></span>
      {#if busy.cancellable}
        <button class="btn" disabled={stopping} onclick={() => { stopping = true; onCancel(); }}>Annuler</button>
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
    padding-top: var(--bar);
    background: var(--scrim);
    z-index: 20;
  }
  .card {
    width: min(440px, 88vw);
    padding: var(--s-5);
    border-radius: var(--r-sheet);
    background: var(--sheet);
    box-shadow: 0 0 0 1px var(--glass-edge), var(--float);
  }
  .head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s-4);
    margin-bottom: var(--s-3);
  }
  h2,
  .pct {
    font-size: 15px;
    font-weight: 600;
  }
  .pct {
    white-space: nowrap;
  }
  .bar {
    position: relative;
    height: 6px;
    border-radius: 3px;
    background: var(--fill-press);
    overflow: hidden;
  }
  .full {
    height: 100%;
    background: var(--accent);
    transform-origin: left;
    transition: transform 300ms linear;
  }
  /* a light passing over the bar: something is going on */
  .sheen {
    position: absolute;
    inset: 0;
    background: linear-gradient(90deg, transparent 35%, rgb(255 255 255 / 0.4) 50%, transparent 65%);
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
    font-size: 12px;
    white-space: nowrap;
  }
  .line span:first-child {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  ol {
    margin: var(--s-4) 0 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 16px 1fr auto;
    align-items: center;
    gap: var(--s-3);
    min-height: 28px;
    color: var(--text-2);
    transition: color var(--motion-default-effects);
  }
  li.now {
    color: var(--text);
    font-weight: 600;
  }
  .time {
    font-size: 12px;
    font-weight: 400;
    color: var(--text-2);
  }
  .mark {
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
  }
  .mark i {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    box-shadow: inset 0 0 0 1.5px var(--text-2);
    transition: transform var(--motion-default-spatial);
  }
  .now .mark i {
    background: var(--accent-text);
    box-shadow: none;
    transform: scale(1.5);
  }
  .still {
    margin-top: var(--s-3);
    font-size: 12px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: var(--s-4);
    min-height: 32px;
    font-size: 12px;
  }
  .row .btn {
    font-size: 13px;
  }
</style>
