<script lang="ts">
  import type { NRect } from "./api";

  let { disp, crop = $bindable(), onchange }: { disp: { x: number; y: number; w: number; h: number }; crop: NRect; onchange: () => void } = $props();

  type Handle = "move" | "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";
  let active: { h: Handle; sx: number; sy: number; start: NRect; id: number } | null = null;
  const MIN = 0.03;

  function down(e: PointerEvent, h: Handle) {
    e.stopPropagation();
    if (e.button !== 0) return;
    active = { h, sx: e.clientX, sy: e.clientY, start: { ...crop }, id: e.pointerId };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (!active || e.pointerId !== active.id) return;
    const dx = (e.clientX - active.sx) / disp.w;
    const dy = (e.clientY - active.sy) / disp.h;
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

  function up(e: PointerEvent) {
    if (!active || e.pointerId !== active.id) return;
    active = null;
    onchange();
  }

  function key(e: KeyboardEvent) {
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
  tabindex="0"
  aria-label="Cadre de recadrage (flèches pour déplacer)"
  aria-valuenow={Math.round(crop.w * crop.h * 100)}
>
  <div class="grid" aria-hidden="true"></div>
  {#each handles as h}
    <span class="h {h}" onpointerdown={(e) => down(e, h)} onpointermove={move} onpointerup={up} onpointercancel={up} aria-hidden="true"></span>
  {/each}
</div>

<style>
  .crop {
    position: absolute;
    border: 1.5px solid rgb(255 255 255 / 0.9);
    box-shadow: 0 0 0 100vmax rgb(8 9 11 / 0.6);
    cursor: move;
    touch-action: none;
  }
  .grid {
    position: absolute;
    inset: 0;
    background:
      linear-gradient(to right, transparent calc(33.33% - 0.5px), rgb(255 255 255 / 0.25) 0 calc(33.33% + 0.5px), transparent 0 calc(66.66% - 0.5px), rgb(255 255 255 / 0.25) 0 calc(66.66% + 0.5px), transparent 0),
      linear-gradient(to bottom, transparent calc(33.33% - 0.5px), rgb(255 255 255 / 0.25) 0 calc(33.33% + 0.5px), transparent 0 calc(66.66% - 0.5px), rgb(255 255 255 / 0.25) 0 calc(66.66% + 0.5px), transparent 0);
    pointer-events: none;
  }
  .h {
    position: absolute;
    width: 22px;
    height: 22px;
    margin: -11px 0 0 -11px;
    display: grid;
    place-items: center;
  }
  .h::after {
    content: "";
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 4px rgb(0 0 0 / 0.5);
    transition: transform var(--motion-fast-spatial);
  }
  .h:hover::after {
    transform: scale(1.3);
  }
  .nw { left: 0; top: 0; cursor: nwse-resize; }
  .n { left: 50%; top: 0; cursor: ns-resize; }
  .ne { left: 100%; top: 0; cursor: nesw-resize; }
  .e { left: 100%; top: 50%; cursor: ew-resize; }
  .se { left: 100%; top: 100%; cursor: nwse-resize; }
  .s { left: 50%; top: 100%; cursor: ns-resize; }
  .sw { left: 0; top: 100%; cursor: nesw-resize; }
  .w { left: 0; top: 50%; cursor: ew-resize; }
</style>
