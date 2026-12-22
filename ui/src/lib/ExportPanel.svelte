<script lang="ts">
  import type { Format } from "./api";
  import type { Edit } from "./doc.svelte";
  import Icon from "./Icon.svelte";
  import Segmented from "./Segmented.svelte";
  import Slider from "./Slider.svelte";

  let { edit, fullSize, busy, onExport, onHugin, onClose }: { edit: Edit; fullSize: [number, number]; busy: boolean; onExport: () => void; onHugin: () => void; onClose: () => void } = $props();

  const FORMATS: { id: Format; label: string; title: string }[] = [
    { id: "jpeg", label: "JPEG", title: "Léger, lu partout" },
    { id: "png", label: "PNG", title: "Sans perte, garde la transparence" },
    { id: "tiff", label: "TIFF", title: "Sans perte, pour la retouche" },
  ];
  const w = $derived(Math.round(fullSize[0] * edit.scale * edit.crop.w));
  const h = $derived(Math.round(fullSize[1] * edit.scale * edit.crop.h));
  const tooBig = $derived(edit.format === "jpeg" && Math.max(w, h) > 65535);
  const megapixels = $derived(((w * h) / 1e6).toFixed(1).replace(".", ","));

  let panel: HTMLDivElement | undefined = $state();
  $effect(() => {
    const before = document.activeElement as HTMLElement | null;
    panel?.querySelector<HTMLElement>("[role=radio][tabindex='0']")?.focus({ focusVisible: false } as FocusOptions);
    // a click anywhere else closes it (its own button does it by itself)
    const outside = (e: PointerEvent) => {
      const t = e.target as Element;
      if (!panel?.contains(t) && !t.closest(".export")) onClose();
    };
    window.addEventListener("pointerdown", outside, true);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      if (panel?.contains(document.activeElement)) before?.focus?.();
    };
  });
</script>

<div class="panel glass" role="dialog" aria-labelledby="export-title" bind:this={panel}>
  <h2 id="export-title">Exporter le panorama</h2>
  <div class="row">
    <span>Format</span>
    <Segmented label="Format" options={FORMATS} value={edit.format} onpick={(id) => (edit.format = id)} />
  </div>
  {#if edit.format === "jpeg"}
    <Slider label="Qualité" text={String(edit.quality)} min={60} max={100} bind:value={edit.quality} />
  {/if}
  <Slider label="Taille" text="{Math.round(edit.scale * 100)} %" min={0.1} max={1} step={0.05} bind:value={edit.scale} />
  <p class="quiet num">{w} × {h} px · {megapixels} Mpx</p>
  {#if tooBig}
    <p class="warn"><Icon name="warn" size={16} />Un JPEG ne dépasse pas 65 535 px de côté : réduisez la taille, ou choisissez PNG ou TIFF.</p>
  {/if}
  <div class="acts">
    <button class="btn" onclick={onHugin} disabled={busy} title="Enregistrer un fichier .pto, à retoucher dans Hugin">Projet Hugin…</button>
    <button class="btn primary" disabled={tooBig || busy} onclick={onExport}>Exporter…</button>
  </div>
</div>

<style>
  .panel {
    display: grid;
    gap: var(--s-3);
    width: 320px;
    padding: var(--s-4);
    border-radius: var(--r-panel);
  }
  h2 {
    font-size: 15px;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-weight: 600;
  }
  .warn {
    display: flex;
    gap: var(--s-2);
    color: var(--warn);
  }
  .acts {
    display: flex;
    justify-content: space-between;
    margin-top: var(--s-1);
  }
</style>
