<script lang="ts">
  import { untrack } from "svelte";
  import { api, fileUrl, inTauri, type AppStatus, type ExportResult, type FillMode, type FillPreview, type Format, type NRect, type Preview, type Projection, type StitchOutcome, type View } from "./api";
  import CropOverlay from "./CropOverlay.svelte";
  import type { BusyState, Runner } from "./types";

  let {
    outcome,
    status,
    run,
    busy,
    baseName = "panorama",
    onStatus,
  }: { outcome: StitchOutcome; status: AppStatus | null; run: Runner; busy: BusyState | null; baseName?: string; onStatus: (s: AppStatus) => void } = $props();

  // --- panorama state --------------------------------------------------------
  let preview = $state<Preview>(untrack(() => outcome.preview));
  let view = $state<View>({ projection: "auto", yaw: 0, pitch: 0, roll: 0 });
  let tab = $state<"projection" | "crop" | "export">("projection");
  let crop = $state<NRect>(untrack(() => outcome.preview.autocrop));
  let cropPreset = $state<"auto" | "bounds" | "custom">("auto");
  const info = $derived(preview.info);
  const base = untrack(() => outcome.info);

  // --- displayed image (kept until the next one is decoded: no flash) -------
  let shown = $state({ path: untrack(() => outcome.preview.path), w: untrack(() => outcome.preview.width), h: untrack(() => outcome.preview.height) });
  let incoming = $state<{ path: string; w: number; h: number } | null>(null);
  $effect(() => {
    if (preview.path !== untrack(() => shown.path)) incoming = { path: preview.path, w: preview.width, h: preview.height };
  });

  let stageW = $state(0);
  let stageH = $state(0);
  const PAD = 28;
  const disp = $derived.by(() => {
    const aw = Math.max(1, stageW - 2 * PAD);
    const ah = Math.max(1, stageH - 2 * PAD);
    const s = Math.min(aw / shown.w, ah / shown.h);
    const w = shown.w * s;
    const h = shown.h * s;
    return { x: (stageW - w) / 2, y: (stageH - h) / 2, w, h };
  });

  // --- projection ----------------------------------------------------------
  const projections = $derived(
    (
      [
        ["auto", "Auto", true],
        ["rectilinear", "Plane", base.hfov <= 150],
        ["cylindrical", "Cylindrique", true],
        ["spherical", "Sphérique", true],
        ["panini", "Panini", base.hfov > 90],
        ["mercator", "Mercator", true],
        ["little_planet", "Petite planète", base.hfov >= 300],
      ] as [Projection, string, boolean][]
    ).filter((p) => p[2]),
  );

  const viewBusy = $derived(!!busy && !busy.modal);

  async function applyView(v: View) {
    const prev = view;
    view = v;
    fillPreview = null;
    const p = await run("Mise à jour de l'aperçu…", () => api.setView(v), { modal: false, cancellable: false });
    if (p) {
      preview = p;
      crop = p.autocrop;
      cropPreset = "auto";
    } else {
      view = prev;
      drag = { dx: 0, dy: 0 };
    }
  }

  // --- drag to re-orient -------------------------------------------------------
  let drag = $state({ dx: 0, dy: 0 });
  let dragStart = $state<{ x: number; y: number; id: number } | null>(null);
  const wrapH = $derived(info.is360 && (view.projection === "auto" || view.projection === "cylindrical" || view.projection === "spherical"));

  function down(e: PointerEvent) {
    if (tab !== "projection" || viewBusy || e.button !== 0) return;
    dragStart = { x: e.clientX - drag.dx, y: e.clientY - drag.dy, id: e.pointerId };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (!dragStart || e.pointerId !== dragStart.id) return;
    drag = { dx: e.clientX - dragStart.x, dy: e.clientY - dragStart.y };
  }
  function up(e: PointerEvent) {
    if (!dragStart || e.pointerId !== dragStart.id) return;
    dragStart = null;
    const { dx, dy } = drag;
    if (Math.hypot(dx, dy) < 3) {
      drag = { dx: 0, dy: 0 };
      return;
    }
    const dYaw = (dx / disp.w) * info.hfov;
    const dPitch = (-dy / disp.h) * info.vfov;
    applyView({ ...view, yaw: view.yaw + dYaw, pitch: Math.max(-90, Math.min(90, view.pitch + dPitch)) });
  }
  function swapped() {
    if (!incoming) return;
    shown = incoming;
    incoming = null;
    drag = { dx: 0, dy: 0 };
  }

  const rotated = $derived(Math.abs(view.yaw) + Math.abs(view.pitch) + Math.abs(view.roll) > 0.01);

  // --- crop & completion -----------------------------------------------------
  // coverage mask computed by the engine (reading the preview's pixels from a
  // <canvas> is blocked: the asset protocol is a different origin)
  const mask = $derived.by(() => {
    const bin = atob(preview.mask);
    const data = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) data[i] = bin.charCodeAt(i);
    return { data, w: preview.mask_width, h: preview.mask_height };
  });

  function computeHoles(r: NRect): number {
    const { data, w, h } = mask;
    const x0 = Math.floor(r.x * w), x1 = Math.min(w, Math.ceil((r.x + r.w) * w));
    const y0 = Math.floor(r.y * h), y1 = Math.min(h, Math.ceil((r.y + r.h) * h));
    let holes = 0, n = 0;
    for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) {
      n++;
      if (data[y * w + x] < 128) holes++;
    }
    return n ? holes / n : 0;
  }
  const holeShare = $derived(computeHoles(crop));
  const hasHoles = $derived(holeShare > 0.0005);

  let fillOn = $state(false);
  let fillMode = $state<FillMode>(untrack(() => (status?.ai_runtime ? "ai" : "fast")));
  let fillPreview = $state<FillPreview | null>(null);
  const fillActive = $derived(fillOn && hasHoles);

  function setPreset(p: "auto" | "bounds") {
    cropPreset = p;
    crop = p === "auto" ? preview.autocrop : preview.bounds;
    if (p === "bounds") fillOn = true;
    refreshFill();
  }

  let fillTimer: ReturnType<typeof setTimeout> | undefined;
  function refreshFill() {
    fillPreview = null;
    clearTimeout(fillTimer);
    if (!fillOn) return;
    fillTimer = setTimeout(async () => {
      if (!fillActive || busy) return;
      const needsDownload = fillMode === "ai" && !status?.ai_model;
      const r = await run(needsDownload ? "Téléchargement du modèle IA…" : "Complétion des bords…", () => api.previewFill($state.snapshot(crop), fillMode), { modal: needsDownload });
      if (r) {
        fillPreview = r;
        if (needsDownload && status) onStatus({ ...status, ai_model: true });
      }
    }, 350);
  }

  // --- export ------------------------------------------------------------------
  let format = $state<Format>("jpeg");
  let quality = $state(92);
  let scale = $state(1);
  let fullSize = $state<[number, number]>([0, 0]);
  let lastExport = $state<ExportResult | null>(null);
  $effect(() => {
    void preview.path;
    api.fullSize().then((s) => (fullSize = s));
  });
  const outW = $derived(Math.round(fullSize[0] * scale * crop.w));
  const outH = $derived(Math.round(fullSize[1] * scale * crop.h));
  const tooBigJpeg = $derived(format === "jpeg" && Math.max(outW, outH) > 65535);
  const mp = $derived(((outW * outH) / 1e6).toFixed(1));

  async function doExport() {
    const ext = format === "jpeg" ? "jpg" : format === "png" ? "png" : "tif";
    let path = `${baseName}_panorama.${ext}`;
    const testPath = (window as unknown as { __PANOCRAFT_TEST_SAVE__?: string }).__PANOCRAFT_TEST_SAVE__;
    if (testPath) path = testPath;
    else if (inTauri) {
      const { save } = await import("@tauri-apps/plugin-dialog");
      const p = await save({ title: "Enregistrer le panorama", defaultPath: path, filters: [{ name: format.toUpperCase(), extensions: [ext] }] });
      if (!p) return;
      path = p;
    }
    const fill: FillMode = fillActive ? fillMode : "none";
    const r = await run("Rendu en pleine résolution…", () => api.export({ path, format, jpeg_quality: quality, scale, crop: $state.snapshot(crop), fill }));
    if (r) {
      lastExport = r;
      if (fill === "ai" && status && !status.ai_model) onStatus({ ...status, ai_model: true });
    }
  }

  async function saveHugin() {
    if (!inTauri) return;
    const { save } = await import("@tauri-apps/plugin-dialog");
    const p = await save({ title: "Projet Hugin", defaultPath: `${baseName}.pto`, filters: [{ name: "Projet Hugin", extensions: ["pto"] }] });
    if (p) await run("Enregistrement du projet…", () => api.saveHuginProject(p), { cancellable: false });
  }

  async function reveal(path: string) {
    if (!inTauri) return;
    const { revealItemInDir } = await import("@tauri-apps/plugin-opener");
    revealItemInDir(path);
  }

  const projName = (n: number) => ({ 0: "plane", 1: "cylindrique", 2: "sphérique", 4: "stéréographique", 5: "Mercator", 12: "Panini" })[n] ?? `projection ${n}`;
</script>

<section class="editor">
  <div class="stage" bind:clientWidth={stageW} bind:clientHeight={stageH} class:dragging={!!dragStart} class:grab={tab === "projection"} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} role="application" aria-label="Aperçu du panorama">
    <div class="pano" class:wrap={wrapH} style:left="{disp.x}px" style:top="{disp.y}px" style:width="{disp.w}px" style:height="{disp.h}px" style:--img="url('{fileUrl(shown.path)}')" style:--dx="{drag.dx}px" style:--dy="{drag.dy}px" class:dim={viewBusy}></div>
    {#if incoming}
      <img class="loader" src={fileUrl(incoming.path)} alt="" onload={swapped} onerror={swapped} />
    {/if}

    {#if fillActive && fillPreview && tab !== "projection"}
      <img class="fill" src={fileUrl(fillPreview.path)} alt="" style:left="{disp.x + fillPreview.crop.x * disp.w}px" style:top="{disp.y + fillPreview.crop.y * disp.h}px" style:width="{fillPreview.crop.w * disp.w}px" style:height="{fillPreview.crop.h * disp.h}px" />
    {/if}

    {#if tab !== "projection"}
      <CropOverlay {disp} bind:crop onchange={() => { cropPreset = "custom"; refreshFill(); }} />
    {/if}

    <div class="chips">
      <span class="chip">{info.is360 ? (info.full_sphere ? "Sphère 360°" : "360°") : `${Math.round(info.hfov)}° × ${Math.round(info.vfov)}°`}</span>
      <span class="chip">{projName(info.projection)}</span>
      <span class="chip">{info.used_images.length} images</span>
      {#if info.approx_images?.length}
        <span class="chip warn" title="Images floues ou sans détail commun : placées d'après le mouvement de la caméra, des raccords peuvent se voir">{info.approx_images.length} image(s) placée(s) d'après le mouvement</span>
      {/if}
      {#if info.unconnected_images.length}
        <span class="chip warn" title="Ces images ne recouvrent pas les autres et ont été écartées">{info.unconnected_images.length} image(s) non reliée(s)</span>
      {/if}
    </div>
    {#if tab === "projection" && !viewBusy}
      <div class="hint chip">Glissez l'image pour la réorienter</div>
    {/if}
  {#if lastExport}
      <div class="done" role="status">
        <div>
          <strong>Panorama enregistré</strong>
          <div class="muted small">{lastExport.width} × {lastExport.height} px · {lastExport.path.split(/[\\/]/).pop()}</div>
        </div>
        <button class="btn" onclick={() => reveal(lastExport!.path)}>Afficher dans le dossier</button>
        <button class="btn ghost" onclick={() => (lastExport = null)} aria-label="Fermer">✕</button>
      </div>
    {/if}
    {#if viewBusy && busy}
      <div class="inline-busy" aria-live="polite">
        <div class="track"><div class="bar" style:transform="scaleX({Math.max(0.04, busy.progress)})"></div></div>
        <span class="chip">{busy.label}</span>
      </div>
    {/if}
  </div>

  <footer>
    <div class="segmented tabs" role="tablist">
      <button role="tab" aria-selected={tab === "projection"} class:on={tab === "projection"} onclick={() => (tab = "projection")}>Projection</button>
      <button role="tab" aria-selected={tab === "crop"} class:on={tab === "crop"} onclick={() => { tab = "crop"; refreshFill(); }}>Recadrage</button>
      <button role="tab" aria-selected={tab === "export"} class:on={tab === "export"} onclick={() => (tab = "export")}>Exporter</button>
    </div>

    <div class="panel">
      {#if tab === "projection"}
        <div class="segmented">
          {#each projections as [id, label]}
            <button aria-pressed={view.projection === id} class:on={view.projection === id} disabled={viewBusy} onclick={() => applyView({ ...view, projection: id })}>{label}</button>
          {/each}
        </div>
        <div class="group">
          <span class="muted small">Inclinaison</span>
          <button class="btn ghost icon" title="Pivoter de -1°" disabled={viewBusy} onclick={() => applyView({ ...view, roll: view.roll - 1 })}>⟲</button>
          <button class="btn ghost icon" title="Pivoter de +1°" disabled={viewBusy} onclick={() => applyView({ ...view, roll: view.roll + 1 })}>⟳</button>
          {#if rotated}
            <button class="btn ghost" disabled={viewBusy} onclick={() => applyView({ ...view, yaw: 0, pitch: 0, roll: 0 })}>Réinitialiser</button>
          {/if}
        </div>
      {:else if tab === "crop"}
        <div class="segmented">
          <button aria-pressed={cropPreset === "auto"} class:on={cropPreset === "auto"} onclick={() => setPreset("auto")}>Sans vide</button>
          <button aria-pressed={cropPreset === "bounds"} class:on={cropPreset === "bounds"} onclick={() => setPreset("bounds")}>Tout le contenu</button>
          <button aria-pressed={cropPreset === "custom"} class:on={cropPreset === "custom"} disabled>Libre</button>
        </div>
        {#if hasHoles}
          <div class="group fillbox">
            <label class="switch">
              <input type="checkbox" bind:checked={fillOn} onchange={refreshFill} />
              Compléter les bords vides
            </label>
            {#if fillOn}
              <div class="segmented small">
                <button aria-pressed={fillMode === "ai"} class:on={fillMode === "ai"} disabled={!status?.ai_runtime} onclick={() => { fillMode = "ai"; refreshFill(); }} title={status?.ai_runtime ? "LaMa : reconstruction réaliste" : "Indisponible sur cette installation"}>IA</button>
                <button aria-pressed={fillMode === "fast"} class:on={fillMode === "fast"} onclick={() => { fillMode = "fast"; refreshFill(); }} title="Interpolation lisse, instantanée">Rapide</button>
              </div>
              {#if fillMode === "ai" && !status?.ai_model}
                <span class="muted small">Le modèle IA (200 Mo) sera téléchargé une fois.</span>
              {:else if fillPreview}
                <span class="muted small">{Math.round(holeShare * 100)} % du cadre inventé · {fillPreview.device}</span>
              {/if}
            {:else}
              <span class="muted small">{Math.round(holeShare * 100)} % du cadre est vide</span>
            {/if}
          </div>
        {/if}
      {:else}
        <div class="segmented">
          {#each [["jpeg", "JPEG"], ["png", "PNG"], ["tiff", "TIFF"]] as [id, label]}
            <button aria-pressed={format === id} class:on={format === id} onclick={() => (format = id as Format)}>{label}</button>
          {/each}
        </div>
        {#if format === "jpeg"}
          <label class="field slider">Qualité {quality}<input type="range" min="60" max="100" bind:value={quality} /></label>
        {/if}
        <label class="field slider" title="{mp} mégapixels">Taille {Math.round(scale * 100)} % · {outW} × {outH} px<input type="range" min="0.1" max="1" step="0.05" bind:value={scale} /></label>
        <div class="group end">
          {#if tooBigJpeg}<span class="chip warn">Trop grand pour JPEG</span>{/if}
          <button class="btn ghost" onclick={saveHugin} title="Pour retoucher dans Hugin">Projet Hugin…</button>
          <button class="btn primary large" disabled={tooBigJpeg || !!busy} onclick={doExport}>Exporter…</button>
        </div>
      {/if}
    </div>
  </footer>

</section>

<style>
  .editor {
    display: grid;
    grid-template-rows: 1fr auto;
    height: 100%;
    position: relative;
  }
  .stage {
    position: relative;
    overflow: hidden;
    background:
      radial-gradient(circle at 50% 40%, #1b1d22 0%, var(--surface-dim) 70%);
    touch-action: none;
  }
  .stage.grab {
    cursor: grab;
  }
  .stage.dragging {
    cursor: grabbing;
  }
  .pano {
    position: absolute;
    /* checkerboard shows empty (transparent) areas */
    background:
      var(--img) center / 100% 100% no-repeat,
      repeating-conic-gradient(#25272c 0% 25%, #1e2024 0% 50%) 0 0 / 16px 16px;
    border-radius: 4px;
    transform: translate(var(--dx), var(--dy));
    transition:
      opacity var(--motion-default-effects),
      filter var(--motion-default-effects);
    box-shadow: 0 12px 40px rgb(0 0 0 / 0.5);
  }
  .stage.dragging .pano {
    transition: none;
  }
  .pano.wrap {
    /* a 360° panorama scrolls endlessly sideways */
    transform: translate(0, var(--dy));
    background:
      var(--img) calc(var(--dx)) 0 / 100% 100% repeat-x,
      repeating-conic-gradient(#25272c 0% 25%, #1e2024 0% 50%) 0 0 / 16px 16px;
  }
  .pano.dim {
    filter: saturate(0.6) brightness(0.8);
  }
  .loader {
    position: absolute;
    width: 1px;
    height: 1px;
    opacity: 0;
    pointer-events: none;
  }
  .fill {
    position: absolute;
    pointer-events: none;
    animation: fadein var(--motion-slow-effects) both;
  }
  @keyframes fadein {
    from {
      opacity: 0;
    }
  }
  .chips {
    position: absolute;
    left: var(--s-4);
    top: var(--s-4);
    display: flex;
    gap: var(--s-2);
    pointer-events: none;
  }
  .hint {
    position: absolute;
    left: 50%;
    bottom: var(--s-4);
    transform: translateX(-50%);
    pointer-events: none;
    animation: fadein var(--motion-slow-effects) both;
  }
  .inline-busy {
    position: absolute;
    inset: 0 0 auto 0;
    display: grid;
    justify-items: center;
    gap: var(--s-3);
    pointer-events: none;
  }
  .inline-busy .track {
    width: 100%;
    height: 3px;
    background: transparent;
  }
  .inline-busy .bar {
    height: 100%;
    background: var(--primary);
    transform-origin: left;
    transition: transform var(--motion-default-spatial);
  }
  footer {
    display: flex;
    align-items: center;
    gap: var(--s-5);
    min-height: 76px;
    padding: var(--s-3) var(--s-5);
    border-top: 1px solid var(--outline-variant);
    background: var(--surface-container-low);
    flex-wrap: wrap;
  }
  .panel {
    flex: 1;
    display: flex;
    align-items: center;
    gap: var(--s-4);
    flex-wrap: wrap;
    min-height: 52px;
    min-width: 0;
  }
  .group {
    display: flex;
    align-items: center;
    gap: var(--s-2);
  }
  .group.end {
    margin-left: auto;
  }
  .fillbox {
    gap: var(--s-4);
  }
  .small {
    font-size: 12px;
  }
  .segmented.small button {
    min-height: 30px;
    padding: 0 var(--s-3);
  }
  .icon {
    width: 40px;
    padding: 0;
    font-size: 18px;
  }
  .slider {
    flex: 1 1 150px;
    min-width: 150px;
    max-width: 260px;
    text-transform: none;
    letter-spacing: 0;
    white-space: nowrap;
  }
  .done {
    position: absolute;
    right: var(--s-5);
    bottom: var(--s-4);
    display: flex;
    align-items: center;
    gap: var(--s-4);
    padding: var(--s-3) var(--s-3) var(--s-3) var(--s-5);
    border-radius: var(--r-l);
    background: var(--surface-container-high);
    box-shadow: 0 12px 32px rgb(0 0 0 / 0.45);
    animation: rise var(--motion-default-spatial) both;
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(24px);
    }
  }
</style>
