<script lang="ts">
  // A sheet at the bottom of the screen: follows the finger, and leaves when it
  // is thrown or dragged down far enough. Tapping beside it closes it too.
  import type { Snippet } from "svelte";
  let { label, onclose, children }: { label: string; onclose: () => void; children: Snippet } = $props();

  let sheet: HTMLDivElement | undefined = $state();
  /** Pixels below its place; `null`: out of the screen. */
  let y = $state<number | null>(null);
  let held = $state.raw<{ id: number; from: number; last: number; at: number; speed: number } | null>(null);
  let leaving = $state(false);

  $effect(() => {
    const before = document.activeElement as HTMLElement | null;
    // laid out once outside, then in
    sheet?.getBoundingClientRect();
    y = 0;
    sheet?.focus({ preventScroll: true });
    return () => before?.focus?.({ preventScroll: true });
  });

  export function close() {
    if (leaving) return;
    leaving = true;
    y = null;
    // (without motion there is no transition to wait for)
    setTimeout(onclose, matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 260);
  }

  function down(e: PointerEvent) {
    if (e.button !== 0 || leaving) return;
    // controls keep their own gestures
    if ((e.target as Element).closest("button, input, [role=slider], [role=radiogroup], .scroller")) return;
    held = { id: e.pointerId, from: e.clientY - (y ?? 0), last: e.clientY, at: e.timeStamp, speed: 0 };
    sheet!.setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (!held || e.pointerId !== held.id) return;
    const dt = Math.max(1, e.timeStamp - held.at);
    held = { ...held, speed: 0.7 * ((e.clientY - held.last) / dt) + 0.3 * held.speed, last: e.clientY, at: e.timeStamp };
    const d = e.clientY - held.from;
    // upwards it resists: there is nothing more to see
    y = d > 0 ? d : -Math.sqrt(-d) * 1.5;
  }
  function up(e: PointerEvent) {
    if (!held || e.pointerId !== held.id) return;
    const fast = held.speed;
    held = null;
    if (fast > 0.45 || (fast > -0.25 && (y ?? 0) > sheet!.offsetHeight * 0.4)) close();
    else y = 0;
  }
</script>

<svelte:window onkeydown={(e) => { if (e.key === "Escape") { e.stopPropagation(); close(); } }} />
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="veil" class:on={!leaving && y !== null} onclick={close}></div>
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="sheet" class:held={!!held} class:leaving inert={leaving} style:transform={y === null ? "translateY(105%)" : `translateY(${y}px)`} role="dialog" aria-modal="true" aria-label={label} tabindex="-1" bind:this={sheet} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up}>
  <div class="grab" aria-hidden="true"></div>
  {@render children()}
</div>

<style>
  .veil {
    position: fixed;
    inset: 0;
    background: var(--scrim);
    opacity: 0;
    transition: opacity var(--motion-default-effects);
    z-index: 40;
  }
  .veil.on {
    opacity: 1;
  }
  .sheet {
    position: fixed;
    inset: auto 0 0;
    max-width: 640px;
    max-height: 88%;
    margin: 0 auto;
    overflow: auto;
    padding: 8px max(20px, var(--safe-right)) calc(20px + var(--safe-bottom)) max(20px, var(--safe-left));
    border-radius: 28px 28px 0 0;
    background: var(--sheet);
    box-shadow: 0 0 0 1px var(--glass-edge), var(--float);
    outline: none;
    touch-action: none;
    transition: transform var(--motion-default-spatial);
    z-index: 41;
  }
  /* what is below when it bounces */
  .sheet::after {
    content: "";
    position: absolute;
    inset: 100% 0 auto;
    height: 60px;
    background: var(--sheet);
  }
  .sheet.held {
    transition: none;
  }
  .sheet.leaving {
    transition: transform 260ms var(--spring-z1);
  }
  .grab {
    width: 36px;
    height: 5px;
    margin: 0 auto 14px;
    border-radius: 3px;
    background: var(--fill-press);
  }
  @media (prefers-reduced-motion: reduce) {
    .sheet.leaving {
      transition: none;
    }
  }
</style>
