<script lang="ts" module>
  // One set, drawn on a 20 px grid with the same 1.5 px round stroke.
  const PATHS = {
    back: "M12 4.5 6.5 10l5.5 5.5",
    forward: "M8 4.5 13.5 10 8 15.5",
    plus: "M10 4.5v11M4.5 10h11",
    close: "M5.5 5.5l9 9M14.5 5.5l-9 9",
    folder: "M2.8 6.2a1.7 1.7 0 0 1 1.7-1.7h3l1.8 2h6.2a1.7 1.7 0 0 1 1.7 1.7v5.6a1.7 1.7 0 0 1-1.7 1.7h-11a1.7 1.7 0 0 1-1.7-1.7z",
    save: "M4.7 3.5h8.6l3.2 3.2v8.6a1.2 1.2 0 0 1-1.2 1.2H4.7a1.2 1.2 0 0 1-1.2-1.2V4.7a1.2 1.2 0 0 1 1.2-1.2zM6.5 3.5v3.7h5.7V3.5M6.2 16.5v-5.2h7.6v5.2",
    left: "M5.2 7.2A6 6 0 1 1 4 11M4.8 3.6v3.9h3.9",
    right: "M14.8 7.2A6 6 0 1 0 16 11M15.2 3.6v3.9h-3.9",
    check: "M4.5 10.5l3.7 3.7 7.3-8.2",
    warn: "M10 3.6l7 12.3H3zM10 8.4v3.4M10 13.9v.1",
  };
  export type IconName = keyof typeof PATHS | "play" | "pause";
</script>

<script lang="ts">
  let { name, size = 18 }: { name: IconName; size?: number } = $props();
</script>

<svg viewBox="0 0 20 20" width={size} height={size} aria-hidden="true">
  {#if name === "play"}
    <path class="solid" d="M7 5.2v9.6L14.8 10z" />
  {:else if name === "pause"}
    <path class="solid" d="M6.3 5.2h1.9v9.6H6.3zM11.8 5.2h1.9v9.6h-1.9z" />
  {:else}
    <path d={PATHS[name]} />
  {/if}
</svg>

<style>
  svg {
    display: block;
    flex-shrink: 0;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .solid {
    fill: currentColor;
  }
</style>
