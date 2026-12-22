<script lang="ts">
  // Which PanoCraft this is, and whether there is a newer one.
  import type { AppStatus } from "./api";
  import { updates } from "./updates.svelte";

  let { status }: { status: AppStatus | null } = $props();
</script>

<span>PanoCraft{status ? ` ${status.version}` : ""}</span>
{#if status?.updates && (!updates.found || updates.later)}
  <span aria-hidden="true">·</span>
  {#if updates.step === "checking"}<span role="status">Recherche…</span>
  {:else if updates.step === "none"}<span role="status">À jour</span>
  {:else}
    {#if updates.error}<span role="alert">{updates.error}</span>{/if}
    <button class="link look" onclick={() => updates.check(true)}>Rechercher une mise à jour</button>
  {/if}
{/if}

<style>
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-text);
    font: inherit;
  }
  .link:hover {
    text-decoration: underline;
  }
  @media (pointer: coarse) {
    .link {
      min-height: 44px;
      padding: 0 4px;
    }
  }
</style>
