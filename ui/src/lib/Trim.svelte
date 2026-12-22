<script lang="ts">
  // The part of the video to use, set directly on its film strip.
  import { fileUrl } from "./api";
  import { clock } from "./doc.svelte";

  let { thumbs, duration, start = $bindable(), end = $bindable(), time, onseek }: { thumbs: string[]; duration: number; start: number; end: number; time: number; onseek: (t: number) => void } = $props();

  const MIN = 0.5;
  let strip: HTMLDivElement | undefined = $state();
  let active: { side: "start" | "end" | "time"; id: number; off: number } | null = $state(null);

  const at = (t: number) => (duration ? (t / duration) * 100 : 0);

  function set(side: "start" | "end", t: number) {
    t = Math.round(t * 10) / 10;
    if (side === "start") start = Math.max(0, Math.min(end - MIN, t));
    else end = Math.min(duration, Math.max(start + MIN, t));
    onseek(side === "start" ? start : end);
  }
  function timeOf(e: PointerEvent) {
    const r = strip!.getBoundingClientRect();
    return ((e.clientX - r.left) / r.width) * duration;
  }
  function down(e: PointerEvent, side: "start" | "end" | "time") {
    if (e.button !== 0) return;
    e.stopPropagation();
    // the handle stays under the pointer where it was taken
    active = { side, id: e.pointerId, off: side === "time" ? 0 : timeOf(e) - (side === "start" ? start : end) };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    if (side === "time") onseek(Math.max(0, Math.min(duration, timeOf(e))));
  }
  function move(e: PointerEvent) {
    if (!active || e.pointerId !== active.id) return;
    const t = timeOf(e) - active.off;
    if (active.side === "time") onseek(Math.max(0, Math.min(duration, t)));
    else set(active.side, t);
  }
  function up(e: PointerEvent) {
    if (active?.id === e.pointerId) active = null;
  }
  function keys(e: KeyboardEvent, side: "start" | "end") {
    const now = side === "start" ? start : end;
    const step = e.shiftKey ? 1 : 0.1;
    const to: Record<string, number> = { ArrowLeft: now - step, ArrowDown: now - step, ArrowRight: now + step, ArrowUp: now + step, Home: 0, End: duration };
    if (!(e.key in to)) return;
    e.preventDefault();
    set(side, to[e.key]);
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="strip" bind:this={strip} onpointerdown={(e) => down(e, "time")} onpointermove={move} onpointerup={up} onpointercancel={up}>
  <div class="film" aria-hidden="true">
    {#each thumbs as t}<img src={fileUrl(t)} alt="" draggable="false" />{/each}
    <div class="out" style:left="0" style:width="{at(start)}%"></div>
    <div class="out" style:right="0" style:width="{100 - at(end)}%"></div>
  </div>
  <div class="head" style:left="{at(time)}%"></div>
  <div class="kept" style:left="{at(start)}%" style:right="{100 - at(end)}%">
    {#each ["start", "end"] as const as side}
      {@const t = side === "start" ? start : end}
      <span
        class="handle {side}"
        class:held={active?.side === side}
        role="slider"
        tabindex="0"
        aria-label={side === "start" ? "Début de la partie utilisée" : "Fin de la partie utilisée"}
        aria-valuemin="0"
        aria-valuemax={duration}
        aria-valuenow={t}
        aria-valuetext={clock(t)}
        onpointerdown={(e) => down(e, side)}
        onpointermove={move}
        onpointerup={up}
        onpointercancel={up}
        onkeydown={(e) => keys(e, side)}
      ></span>
    {/each}
  </div>
</div>

<style>
  .strip {
    position: relative;
    height: 52px;
    margin: 0 14px;
    touch-action: none;
  }
  .film {
    position: absolute;
    inset: 0;
    display: flex;
    overflow: hidden;
    background: var(--well);
  }
  .film img {
    flex: 1;
    min-width: 0;
    height: 100%;
    object-fit: cover;
  }
  .out {
    position: absolute;
    top: 0;
    bottom: 0;
    background: var(--stage);
    opacity: 0.72;
  }
  .kept {
    position: absolute;
    top: -3px;
    bottom: -3px;
    border: solid var(--accent);
    border-width: 3px 0;
    pointer-events: none;
  }
  .handle {
    position: absolute;
    top: -3px;
    bottom: -3px;
    width: 14px;
    display: grid;
    place-items: center;
    background: var(--accent);
    cursor: ew-resize;
    pointer-events: auto;
    touch-action: none;
  }
  /* a wider catch than what is drawn */
  .handle::before {
    content: "";
    position: absolute;
    inset: 0 -7px;
  }
  @media (pointer: coarse) {
    .handle::before {
      inset: -4px -16px;
    }
  }
  .handle::after {
    content: "";
    width: 2px;
    height: 18px;
    border-radius: 1px;
    background: #fff;
    transition: transform var(--motion-fast-spatial);
  }
  .handle:hover::after,
  .handle.held::after {
    transform: scaleY(1.35);
  }
  .start {
    right: 100%;
    border-radius: 8px 0 0 8px;
  }
  .end {
    left: 100%;
    border-radius: 0 8px 8px 0;
  }
  .handle:focus-visible {
    outline: 2px solid var(--on-accent);
    outline-offset: -4px;
  }
  .head {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: #fff;
    box-shadow: 0 0 0 0.5px rgb(0 0 0 / 0.5);
    pointer-events: none;
  }
</style>
