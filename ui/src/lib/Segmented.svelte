<script lang="ts" generics="T extends string">
  // One choice among a few. The lit part slides (clip-path: no layout, and its
  // corners keep their shape whatever the widths).
  type Option = { id: T; label: string; title?: string; disabled?: boolean };
  let { options, value, onpick, label, tabs = false, fill = false }: { options: Option[]; value: T | null; onpick: (id: T) => void; label: string; tabs?: boolean; fill?: boolean } = $props();

  let track: HTMLDivElement | undefined = $state();
  let width = $state(0);
  let scroller: HTMLDivElement | undefined = $state();
  /** There is more on that side: the row fades out there. */
  let beyond = $state({ left: false, right: false });
  const look = () => {
    if (scroller) beyond = { left: scroller.scrollLeft > 2, right: scroller.scrollLeft + scroller.clientWidth < scroller.scrollWidth - 2 };
  };
  $effect(() => {
    void [width, options];
    const o = new ResizeObserver(look);
    if (scroller) o.observe(scroller);
    look();
    return () => o.disconnect();
  });
  let lit = $state<{ l: number; r: number } | null>(null);
  // on a narrow screen the row scrolls: the choice is brought into view
  $effect(() => {
    track?.querySelector<HTMLElement>(`[data-id="${value}"]`)?.scrollIntoView({ block: "nearest", inline: "center", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  });
  $effect(() => {
    void [options, width];
    const b = track?.querySelector<HTMLElement>(`[data-id="${value}"]`);
    lit = b && track ? { l: b.offsetLeft, r: track.clientWidth - b.offsetLeft - b.offsetWidth } : null;
  });

  function keys(e: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    e.stopPropagation();
    const free = options.filter((o) => !o.disabled);
    const next = free[(free.findIndex((o) => o.id === value) + step + free.length) % free.length];
    onpick(next.id);
    track?.querySelector<HTMLElement>(`[data-id="${next.id}"]`)?.focus();
  }
  // the only one reached with Tab; arrows go to the others
  const entry = $derived(options.some((o) => o.id === value) ? value : options.find((o) => !o.disabled)?.id);
</script>

<div class="scroller" class:fill class:left={beyond.left} class:right={beyond.right} bind:this={scroller} onscroll={look}>
<!-- svelte-ignore a11y_interactive_supports_focus -->
<div class="segmented" class:tabs role={tabs ? "tablist" : "radiogroup"} aria-label={label} bind:this={track} bind:clientWidth={width} onkeydown={keys}>
  <span class="lit" class:none={!lit} style:clip-path={lit ? `inset(2px ${lit.r}px 2px ${lit.l}px round var(--r-seg))` : undefined}></span>
  {#each options as o (o.id)}
    <button
      type="button"
      data-id={o.id}
      role={tabs ? "tab" : "radio"}
      aria-selected={tabs ? o.id === value : undefined}
      aria-checked={tabs ? undefined : o.id === value}
      tabindex={o.id === entry ? 0 : -1}
      class:on={o.id === value}
      disabled={o.disabled}
      title={o.title}
      onclick={() => onpick(o.id)}>{o.label}</button
    >
  {/each}
</div>
</div>

<style>
  .scroller {
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
    border-radius: var(--r-control);
  }
  .left,
  .right {
    mask-image: linear-gradient(to right, #000 calc(100% - 28px), transparent);
  }
  .left {
    mask-image: linear-gradient(to left, #000 calc(100% - 28px), transparent);
  }
  .left.right {
    mask-image: linear-gradient(to right, transparent, #000 28px calc(100% - 28px), transparent);
  }
  .fill,
  .fill .segmented {
    width: 100%;
  }
  .fill .segmented {
    width: max-content;
    min-width: 100%;
  }
  .fill button {
    flex: 1;
  }
  .segmented {
    position: relative;
    display: inline-flex;
    flex-shrink: 0;
    padding: 2px;
    border-radius: var(--r-control);
    background: var(--fill);
  }
  .lit {
    position: absolute;
    inset: 0;
    background: var(--thumb);
    transition:
      clip-path var(--motion-default-spatial),
      opacity var(--motion-default-effects);
  }
  .lit.none {
    opacity: 0;
  }
  button {
    position: relative;
    min-height: 28px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--r-seg);
    background: transparent;
    color: var(--text-2);
    font-weight: 600;
    white-space: nowrap;
    transition:
      color var(--motion-default-effects),
      background-color var(--motion-default-effects),
      transform var(--motion-control-squish);
  }
  button:hover:not(.on) {
    color: var(--text);
    background: var(--fill);
  }
  button:active {
    transform: scale(0.96);
  }
  button.on {
    color: var(--text);
  }
  @media (pointer: coarse) {
    button {
      min-height: 38px;
      padding: 0 14px;
    }
  }
  button:disabled {
    opacity: 0.4;
    pointer-events: none;
  }
</style>
