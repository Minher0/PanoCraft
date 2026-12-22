<script lang="ts">
  // A newer version is there: what it changes, and the button that installs it.
  import Icon from "./Icon.svelte";
  import { drop } from "./motion";
  import { phone } from "./phone.svelte";
  import { updates } from "./updates.svelte";

  let reading = $state(false);

  /** The little Markdown the changelog uses, as text: nothing of it is HTML. */
  const blocks = $derived(
    (updates.found?.notes ?? "")
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean)
      .map((l) => {
        const kind = l.startsWith("#") ? "h" : /^[-*] /.test(l) ? "li" : "p";
        const text = l.replace(/^(#+|[-*]) /, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").replaceAll("`", "");
        return { kind, runs: text.split("**") };
      }),
  );
  const size = $derived(updates.found ? Math.max(1, Math.round(updates.found.size / 1e6)) : 0);
</script>

{#if updates.found && !updates.later}
  <section class="update" aria-label="Mise à jour" transition:drop>
    <div class="head">
      <div>
        <h2>PanoCraft {updates.found.version} est disponible</h2>
        <p class="quiet num" aria-live="polite">
          {#if updates.step === "loading"}Téléchargement… {Math.round(updates.progress * 100)} %
          {:else if updates.step === "ready"}Prête à être installée
          {:else}{size} Mo{phone ? "" : " · PanoCraft se rouvre tout seul"}{/if}
        </p>
      </div>
      {#if updates.step !== "loading"}
        <button class="btn icon plain" onclick={() => (updates.later = true)} title="Plus tard" aria-label="Plus tard"><Icon name="close" size={16} /></button>
      {/if}
    </div>
    {#if updates.step === "loading"}
      <div class="track" role="progressbar" aria-label="Téléchargement" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(updates.progress * 100)}><i style:transform="scaleX({updates.progress})"></i></div>
    {/if}
    {#if reading}
      <div class="notes">
        {#each blocks as b}
          <svelte:element this={b.kind === "h" ? "h3" : "p"} class={b.kind}>{#each b.runs as run, i}{#if i % 2}<strong>{run}</strong>{:else}{run}{/if}{/each}</svelte:element>
        {/each}
      </div>
    {/if}
    {#if updates.error}<p class="wrong" role="alert">{updates.error}</p>{/if}
    <div class="acts">
      <button class="btn" class:large={phone} onclick={() => (reading = !reading)} aria-expanded={reading}>{reading ? "Masquer" : "Ce qui change"}</button>
      <button class="btn primary install" class:large={phone} onclick={() => updates.install()} disabled={updates.step === "loading"}>{updates.step === "ready" ? "Installer" : "Mettre à jour"}</button>
    </div>
  </section>
{/if}

<style>
  .update {
    display: grid;
    gap: var(--s-3);
    padding: var(--s-4);
    border-radius: var(--r-panel);
    background: var(--sheet);
    box-shadow: var(--float);
    text-align: left;
  }
  .head {
    display: flex;
    align-items: start;
    justify-content: space-between;
    gap: var(--s-2);
  }
  h2 {
    font-size: 16px;
    font-weight: 600;
  }
  .track {
    height: 4px;
    border-radius: var(--r-pill);
    background: var(--fill);
    overflow: hidden;
  }
  .track i {
    display: block;
    height: 100%;
    background: var(--accent);
    transform-origin: left;
  }
  .notes {
    display: grid;
    gap: 6px;
    max-height: 38vh;
    padding: var(--s-3) var(--s-4);
    border-radius: var(--r-control);
    background: var(--sheet-inset);
    overflow: auto;
    overscroll-behavior: contain;
    user-select: text;
  }
  .notes h3 {
    margin-top: 6px;
    font-size: 13px;
    font-weight: 600;
    color: var(--text-2);
  }
  .notes .li {
    padding-left: 14px;
    text-indent: -14px;
  }
  .notes .li::before {
    content: "•";
    display: inline-block;
    width: 14px;
    text-indent: 0;
  }
  .wrong {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    justify-content: end;
    gap: var(--s-2);
  }
  @media (max-width: 699px) {
    .acts .btn {
      flex: 1;
    }
  }
</style>
