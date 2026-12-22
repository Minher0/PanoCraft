<script lang="ts">
  // The controls of a screen, floating under the picture: a panorama is wide and
  // low, so the free room is above and below it, never at its sides. One line of
  // controls and one of explanations, whose height never changes.
  import type { Snippet } from "svelte";
  let { controls, caption, action, progress = null, height = $bindable(0) }: { controls: Snippet; caption: Snippet; action?: Snippet; progress?: number | null; height?: number } = $props();
</script>

<div class="palette glass" role="group" aria-label="Réglages" bind:offsetHeight={height}>
  <div class="controls">{@render controls()}</div>
  <div class="caption">{@render caption()}</div>
  {#if action}<div class="action">{@render action()}</div>{/if}
  {#if progress !== null}
    <div class="run"><div style:transform="scaleX({Math.max(0.04, progress)})"></div></div>
  {/if}
</div>

<style>
  .palette {
    position: absolute;
    left: 50%;
    bottom: calc(var(--s-4) + var(--safe-bottom));
    width: min(900px, calc(100% - 32px - var(--safe-left) - var(--safe-right)));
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
  @media (max-width: 699px) {
    .caption > :global(.num:last-child) {
      white-space: nowrap;
    }
  }
  .action {
    display: grid;
    margin-top: 8px;
  }
  /* narrow: one row for each group, the whole width for all */
  @media (max-width: 699px) {
    .palette {
      display: flex;
      flex-direction: column;
      gap: 6px;
      bottom: calc(8px + var(--safe-bottom));
      width: calc(100% - 16px);
      padding: 10px;
      border-radius: 26px;
    }
    /* its groups are then rows of the palette, which can set their order */
    .controls {
      display: contents;
    }
    .controls > :global(*) {
      margin-left: 0;
    }
    .caption {
      order: 2;
      margin: 0;
    }
    .action {
      order: 4;
      margin: 0;
    }
    .controls > :global(.rule),
    .controls > :global(.name) {
      display: none;
    }
    .caption {
      flex-wrap: wrap;
      gap: 0 var(--s-4);
      min-height: 34px;
      white-space: normal;
      font-size: 13px;
      line-height: 1.3;
    }
  }
  /* low (a phone on its side): a single row, the picture needs the rest */
  @media (max-height: 499px) {
    .palette {
      display: flex;
      align-items: center;
      gap: var(--s-3);
      bottom: calc(8px + var(--safe-bottom));
      width: calc(100% - 24px - var(--safe-left) - var(--safe-right));
      padding: 8px;
    }
    .controls {
      flex: 1;
      min-width: 0;
      flex-wrap: nowrap;
    }
    .caption {
      display: none;
    }
    .action {
      margin: 0;
    }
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
