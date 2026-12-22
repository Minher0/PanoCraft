<script lang="ts">
  import type { NRect } from "./api";

  let { disp, crop = $bindable(), fixed = false, zoom = 1, pinching = false, onchange }: { disp: { x: number; y: number; w: number; h: number }; crop: NRect; fixed?: boolean; zoom?: number; pinching?: boolean; onchange: () => void } = $props();

  type Handle = "move" | "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";
  let active = $state.raw<{ h: Handle; sx: number; sy: number; start: NRect; id: number } | null>(null);
  const MIN = 0.03;

  function down(e: PointerEvent, h: Handle) {
    e.stopPropagation();
    if (e.button !== 0 || fixed || pinching) return;
    active = { h, sx: e.clientX, sy: e.clientY, start: { ...crop }, id: e.pointerId };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (!active || e.pointerId !== active.id) return;
    const dx = (e.clientX - active.sx) / disp.w / zoom;
    const dy = (e.clientY - active.sy) / disp.h / zoom;
    const s = active.start;
    let x0 = s.x, y0 = s.y, x1 = s.x + s.w, y1 = s.y + s.h;
    if (active.h === "move") {
      const mx = Math.max(-x0, Math.min(1 - x1, dx));
      const my = Math.max(-y0, Math.min(1 - y1, dy));
      x0 += mx; x1 += mx; y0 += my; y1 += my;
    } else {
      if (active.h.includes("w")) x0 = Math.max(0, Math.min(x1 - MIN, x0 + dx));
      if (active.h.includes("e")) x1 = Math.min(1, Math.max(x0 + MIN, x1 + dx));
      if (active.h.includes("n")) y0 = Math.max(0, Math.min(y1 - MIN, y0 + dy));
      if (active.h.includes("s")) y1 = Math.min(1, Math.max(y0 + MIN, y1 + dy));
    }
    crop = { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
  }

  // a second finger: the first one was not moving the frame after all
  $effect(() => {
    if (pinching && active) {
      crop = active.start;
      active = null;
    }
  });

  function up(e: PointerEvent) {
    if (!active || e.pointerId !== active.id) return;
    active = null;
    onchange();
  }

  function key(e: KeyboardEvent) {
    if (fixed) return;
    e.stopPropagation();
    const step = e.shiftKey ? 0.02 : 0.005;
    const d: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    const v = d[e.key];
    if (!v) return;
    e.preventDefault();
    crop = { ...crop, x: Math.max(0, Math.min(1 - crop.w, crop.x + v[0])), y: Math.max(0, Math.min(1 - crop.h, crop.y + v[1])) };
    onchange();
  }

  const r = $derived({ x: disp.x + crop.x * disp.w, y: disp.y + crop.y * disp.h, w: crop.w * disp.w, h: crop.h * disp.h });
  const handles: Handle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];
</script>

<div
  class="crop"
  class:fixed
  class:active={!!active}
  style:left="{r.x}px"
  style:top="{r.y}px"
  style:width="{r.w}px"
  style:height="{r.h}px"
  onpointerdown={(e) => down(e, "move")}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={up}
  onkeydown={key}
  role="slider"
  tabindex={fixed ? -1 : 0}
  aria-label="Cadre de recadrage (flèches pour déplacer)"
  aria-valuenow={Math.round(crop.w * crop.h * 100)}
>
  <div class="grid" aria-hidden="true"></div>
  {#if !fixed}
  {#each handles as h}
    <span class="h {h}" onpointerdown={(e) => down(e, h)} onpointermove={move} onpointerup={up} onpointercancel={up} aria-hidden="true"></span>
  {/each}
  {/if}
</div>

<style>
  .crop {
    position: absolute;
    outline: 1px solid var(--text);
    box-shadow: 0 0 0 100vmax color-mix(in srgb, var(--stage) 72%, transparent);
    cursor: move;
    touch-action: none;
    transition: box-shadow var(--motion-default-effects);
  }
  /* what is left out shows better while the frame moves */
  .crop.active {
    box-shadow: 0 0 0 100vmax color-mix(in srgb, var(--stage) 50%, transparent);
  }
  .crop.fixed {
    outline: none;
    cursor: default;
  }
  .crop:focus-visible {
    outline: 2px solid var(--accent);
  }
  /* thirds, only when they are of use */
  .grid {
    position: absolute;
    inset: 0;
    opacity: 0;
    background:
      linear-gradient(to right, transparent calc(33.33% - 0.5px), rgb(255 255 255 / 0.45) 0 calc(33.33% + 0.5px), transparent 0 calc(66.66% - 0.5px), rgb(255 255 255 / 0.45) 0 calc(66.66% + 0.5px), transparent 0),
      linear-gradient(to bottom, transparent calc(33.33% - 0.5px), rgb(255 255 255 / 0.45) 0 calc(33.33% + 0.5px), transparent 0 calc(66.66% - 0.5px), rgb(255 255 255 / 0.45) 0 calc(66.66% + 0.5px), transparent 0);
    pointer-events: none;
    transition: opacity var(--motion-default-effects);
  }
  .active .grid {
    opacity: 1;
  }
  /* corners and bars, drawn outside the picture they frame */
  .h {
    position: absolute;
    width: 32px;
    height: 32px;
    translate: -50% -50%;
    /* the same size however close one looks */
    scale: calc(1 / var(--z, 1));
    display: grid;
    place-items: center;
  }
  .h::after {
    content: "";
    box-sizing: border-box;
    background: var(--text);
    border-radius: 2px;
    filter: drop-shadow(0 0 1px var(--stage));
    transition: transform var(--motion-fast-spatial);
  }
  @media (pointer: coarse) {
    .h {
      width: 48px;
      height: 48px;
    }
  }
  .h:hover::after {
    transform: scale(1.15);
  }
  .n::after,
  .s::after {
    width: 28px;
    height: 4px;
  }
  .e::after,
  .w::after {
    width: 4px;
    height: 28px;
  }
  .nw::after,
  .ne::after,
  .sw::after,
  .se::after {
    width: 22px;
    height: 22px;
    background: none;
    border: 0 solid var(--text);
  }
  .nw::after { border-width: 4px 0 0 4px; translate: 9px 9px; }
  .ne::after { border-width: 4px 4px 0 0; translate: -9px 9px; }
  .sw::after { border-width: 0 0 4px 4px; translate: 9px -9px; }
  .se::after { border-width: 0 4px 4px 0; translate: -9px -9px; }
  .nw { left: 0; top: 0; cursor: nwse-resize; }
  .n { left: 50%; top: 0; cursor: ns-resize; }
  .ne { left: 100%; top: 0; cursor: nesw-resize; }
  .e { left: 100%; top: 50%; cursor: ew-resize; }
  .se { left: 100%; top: 100%; cursor: nwse-resize; }
  .s { left: 50%; top: 100%; cursor: ns-resize; }
  .sw { left: 0; top: 100%; cursor: nesw-resize; }
  .w { left: 0; top: 50%; cursor: ew-resize; }
</style>
