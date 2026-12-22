<script lang="ts">
  // The controls of a screen, floating under the picture: a panorama is wide and
  // low, so the free room is above and below it, never at its sides. One line of
  // controls and one of explanations, whose height never changes.
  import type { Snippet } from "svelte";
  let { controls, caption, progress = null, height = $bindable(0) }: { controls: Snippet; caption: Snippet; progress?: number | null; height?: number } = $props();
</script>

<div class="palette glass" role="group" aria-label="Réglages" bind:offsetHeight={height}>
  <div class="controls">{@render controls()}</div>
  <div class="caption">{@render caption()}</div>
  {#if progress !== null}
    <div class="run"><div style:transform="scaleX({Math.max(0.04, progress)})"></div></div>
  {/if}
</div>

<style>
  .palette {
    position: absolute;
    left: 50%;
    bottom: var(--s-4);
    width: min(900px, calc(100% - 32px));
    translate: -50% 0;
    padding: 10px 10px 8px;
    border-radius: var(--r-panel);
    z-index: 10;
  }
  .controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s-2) var(--s-4);
    min-height: 32px;
  }
  .caption {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s-4);
    min-height: 28px;
    margin-top: 4px;
    padding: 0 6px;
    color: var(--text-2);
    font-size: 12px;
    white-space: nowrap;
  }
  /* the work under way, along the top edge */
  .run {
    position: absolute;
    inset: 0 var(--r-panel) auto;
    height: 2px;
    border-radius: 1px;
    overflow: hidden;
    animation: late var(--motion-default-effects) 350ms both;
  }
  .run div {
    height: 100%;
    background: var(--accent-text);
    transform-origin: left;
    transition: transform var(--motion-default-effects);
  }
  @keyframes late {
    from {
      opacity: 0;
    }
  }
</style>
