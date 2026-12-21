<script lang="ts">
  import { untrack } from "svelte";
  import { api, fileUrl, inTauri, pickSave, type AppStatus, type ExportResult, type FillMode, type Format, type NRect, type Preview, type Projection, type View } from "./api";
  import CropOverlay from "./CropOverlay.svelte";
  import type { CropPreset, Doc, Edit } from "./doc.svelte";

  let { doc, status, onStatus }: { doc: Doc; status: AppStatus | null; onStatus: (s: AppStatus) => void } = $props();

  // --- panorama state --------------------------------------------------------
  // (this component only exists while the document has an assembled panorama)
  const edit = $derived(doc.edit as Edit);
  const preview = $derived(doc.preview as Preview);
  const busy = $derived(doc.busy);
  const info = $derived(preview.info);
  const base = $derived(doc.outcome!.info);

  // --- displayed image (kept until the next one is decoded: no flash) -------
  type Shift = { dx: number; dy: number };
  /** `at`: the drags it already contains, all added up since the start. */
  type Picture = { path: string; w: number; h: number; at: Shift };
  let computedAt: Shift = { dx: 0, dy: 0 };
  const pictureOf = (p: Preview): Picture => ({ path: p.path, w: p.width, h: p.height, at: computedAt });
  let shown = $state<Picture>(untrack(() => pictureOf(preview)));
  let incoming = $state<Picture | null>(null);
  $effect(() => {
    if (preview.path !== untrack(() => shown.path)) incoming = pictureOf(preview);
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

  // The view asked last is computed as soon as the one under way is ready:
  // the user never has to wait before moving the picture again.
  let wanted: { view: View; at: Shift } | null = null;
  let applying = false;
  async function applyView(v: View) {
    let good = applying ? null : $state.snapshot(edit.view);
    edit.view = v;
    wanted = { view: v, at: { ...counted } };
    fillAsked++;
    doc.fillPreview = null;
    doc.dirty = true;
    if (applying) return;
    applying = true;
    try {
      while (wanted) {
        const { view, at } = wanted;
        wanted = null;
        const p = await doc.run("Calcul de l'aperçu…", () => api.setView(doc.id, view), { modal: false, cancellable: false });
        if (p) {
          good = view;
          computedAt = at;
          doc.preview = p;
          // same framing on the new picture; a hand-drawn frame means nothing there
          if (edit.cropPreset === "custom" || (edit.cropPreset === "filled" && !hasInner(p))) edit.cropPreset = "auto";
          edit.crop = frame(p, edit.cropPreset);
        } else if (!wanted) {
          if (good) edit.view = good;
          moved = counted = { ...(incoming ?? shown).at };
        }
      }
    } finally {
      applying = false;
    }
  }

  // --- drag to re-orient -------------------------------------------------------
  /** All the drags since the start, and those already counted in the view asked. */
  let moved = $state<Shift>({ dx: 0, dy: 0 });
  let counted: Shift = { dx: 0, dy: 0 };
  /** What the picture on screen does not contain yet. */
  const drag = $derived({ dx: moved.dx - shown.at.dx, dy: moved.dy - shown.at.dy });
  let dragStart = $state<{ x: number; y: number; id: number } | null>(null);
  const wrapH = $derived(info.is360 && (edit.view.projection === "auto" || edit.view.projection === "cylindrical" || edit.view.projection === "spherical"));

  function down(e: PointerEvent) {
    if (edit.tab !== "projection" || busy?.modal || e.button !== 0) return;
    dragStart = { x: e.clientX - moved.dx, y: e.clientY - moved.dy, id: e.pointerId };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (!dragStart || e.pointerId !== dragStart.id) return;
    moved = { dx: e.clientX - dragStart.x, dy: e.clientY - dragStart.y };
  }
  function up(e: PointerEvent) {
    if (!dragStart || e.pointerId !== dragStart.id) return;
    dragStart = null;
    const [dx, dy] = [moved.dx - counted.dx, moved.dy - counted.dy];
    if (Math.hypot(dx, dy) < 3) {
      moved = { ...counted };
      return;
    }
    counted = { ...moved };
    const dYaw = (dx / disp.w) * info.hfov;
    const dPitch = (-dy / disp.h) * info.vfov;
    const v = edit.view;
    applyView({ ...v, yaw: v.yaw + dYaw, pitch: Math.max(-90, Math.min(90, v.pitch + dPitch)) });
  }
  /** Arrow keys: same as dragging, 5 degrees at a time. */
  function keys(e: KeyboardEvent) {
    if (edit.tab !== "projection" || busy?.modal) return;
    const step: Record<string, [number, number]> = { ArrowLeft: [-5, 0], ArrowRight: [5, 0], ArrowUp: [0, 5], ArrowDown: [0, -5] };
    const d = step[e.key];
    if (!d) return;
    e.preventDefault();
    applyView({ ...edit.view, yaw: edit.view.yaw + d[0], pitch: Math.max(-90, Math.min(90, edit.view.pitch + d[1])) });
  }
  function swapped() {
    if (!incoming) return;
    shown = incoming;
    incoming = null;
  }

  const rotated = $derived(Math.abs(edit.view.yaw) + Math.abs(edit.view.pitch) + Math.abs(edit.view.roll) > 0.01);

  // --- crop & completion -----------------------------------------------------
  // coverage mask computed by the engine (reading the preview's pixels from a
  // <canvas> is blocked: the asset protocol is a different origin)
  const mask = $derived.by(() => {
    const bin = atob(preview.mask);
    const data = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) data[i] = bin.charCodeAt(i);
    return { data, w: preview.mask_width, h: preview.mask_height };
  });

  /** Share of the frame that is empty; cells only partly in the frame are not counted. */
  function computeHoles(r: NRect): number {
    const { data, w, h } = mask;
    const x0 = Math.ceil(r.x * w - 0.01), x1 = Math.min(w, Math.floor((r.x + r.w) * w + 0.01));
    const y0 = Math.ceil(r.y * h - 0.01), y1 = Math.min(h, Math.floor((r.y + r.h) * h + 0.01));
    let holes = 0, n = 0;
    for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) {
      n++;
      if (data[y * w + x] < 128) holes++;
    }
    return n ? holes / n : 0;
  }
  const holeShare = $derived(computeHoles(edit.crop));
  const hasHoles = $derived(holeShare > 0);
  const fillActive = $derived(edit.fillOn && hasHoles);
  const percent = (v: number) => (v < 0.01 ? "moins de 1" : String(Math.round(v * 100)));

  /** Holes in the middle of the picture reduce the largest full rectangle. */
  const hasInner = (p: Preview) => p.autocrop_filled.w * p.autocrop_filled.h > p.autocrop.w * p.autocrop.h * 1.001;
  const inner = $derived(hasInner(preview));
  const frame = (p: Preview, preset: CropPreset): NRect => (preset === "bounds" ? p.bounds : preset === "filled" ? p.autocrop_filled : p.autocrop);

  function setPreset(p: "auto" | "filled" | "bounds") {
    edit.cropPreset = p;
    edit.crop = frame(preview, p);
    if (p !== "auto") edit.fillOn = true;
    changed();
  }
  function changed() {
    doc.dirty = true;
    refreshFill();
  }

  let fillTimer: ReturnType<typeof setTimeout> | undefined;
  let fillAsked = 0;
  function refreshFill() {
    const mine = ++fillAsked;
    doc.fillPreview = null;
    clearTimeout(fillTimer);
    if (!edit.fillOn) return;
    fillTimer = setTimeout(async () => {
      if (!fillActive) return;
      // the frame changed during another computation: once it is over
      if (busy) return refreshFill();
      const needsDownload = edit.fillMode === "ai" && !status?.ai_model;
      const r = await doc.run(needsDownload ? "Téléchargement du modèle IA…" : "Remplissage des zones vides…", () => api.previewFill(doc.id, $state.snapshot(edit.crop), edit.fillMode), { modal: needsDownload });
      if (r) {
        // not if the frame or the view changed meanwhile
        if (mine === fillAsked) doc.fillPreview = r;
        if (needsDownload && status) onStatus({ ...status, ai_model: true });
      }
    }, 350);
  }
  $effect(() => () => clearTimeout(fillTimer));
  // the crop and export screens show the filled picture (also in a project just opened)
  $effect(() => {
    if (edit.tab !== "projection") untrack(() => { if (!doc.fillPreview) refreshFill(); });
  });
  $effect(() => {
    if (status && !status.ai_runtime && untrack(() => edit.fillMode) === "ai") edit.fillMode = "fast";
  });

  // --- export ------------------------------------------------------------------
  let fullSize = $state<[number, number]>([0, 0]);
  $effect(() => {
    void preview.path;
    api.fullSize(doc.id).then((s) => (fullSize = s)).catch(() => {});
  });
  const outW = $derived(Math.round(fullSize[0] * edit.scale * edit.crop.w));
  const outH = $derived(Math.round(fullSize[1] * edit.scale * edit.crop.h));
  const tooBigJpeg = $derived(edit.format === "jpeg" && Math.max(outW, outH) > 65535);
  const mp = $derived(((outW * outH) / 1e6).toFixed(1));
  const lastExport = $derived<ExportResult | null>(doc.lastExport);

  async function doExport() {
    const { format, quality, scale } = edit;
    const ext = format === "jpeg" ? "jpg" : format === "png" ? "png" : "tif";
    const path = await pickSave("Enregistrer le panorama", `${doc.baseName}_panorama.${ext}`, format.toUpperCase(), ext);
    if (!path) return;
    const fill: FillMode = fillActive ? edit.fillMode : "none";
    const crop = $state.snapshot(edit.crop);
    const r = await doc.run("Rendu en pleine résolution…", () => api.export(doc.id, { path, format, jpeg_quality: quality, scale, crop, fill }), { plan: fill === "none" ? "export" : "exportFill" });
    if (r) {
      doc.lastExport = r;
      if (fill === "ai" && status && !status.ai_model) onStatus({ ...status, ai_model: true });
    }
  }

  async function saveHugin() {
    const p = await pickSave("Projet Hugin", `${doc.baseName}.pto`, "Projet Hugin", "pto");
    if (p) await doc.run("Enregistrement du projet…", () => api.saveHuginProject(doc.id, p), { cancellable: false });
  }

  async function reveal(path: string) {
    if (!inTauri) return;
    const { revealItemInDir } = await import("@tauri-apps/plugin-opener");
    revealItemInDir(path);
  }

  const projName = (n: number) => ({ 0: "plane", 1: "cylindrique", 2: "sphérique", 4: "stéréographique", 5: "Mercator", 12: "Panini" })[n] ?? `projection ${n}`;
</script>

<section class="editor">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="stage" bind:clientWidth={stageW} bind:clientHeight={stageH} class:dragging={!!dragStart} class:grab={edit.tab === "projection"} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} onkeydown={keys} role="application" tabindex="0" aria-label="Aperçu du panorama (flèches pour le réorienter)">
    <div class="pano" class:wrap={wrapH} style:left="{disp.x}px" style:top="{disp.y}px" style:width="{disp.w}px" style:height="{disp.h}px" style:--img="url('{fileUrl(shown.path)}')" style:--dx="{drag.dx}px" style:--dy="{drag.dy}px" class:dim={viewBusy}></div>
    {#if incoming}
      <img class="loader" src={fileUrl(incoming.path)} alt="" onload={swapped} onerror={swapped} />
    {/if}

    {#if fillActive && doc.fillPreview && edit.tab !== "projection"}
      {@const fillPreview = doc.fillPreview}
      <img class="fill" src={fileUrl(fillPreview.path)} alt="" style:left="{disp.x + fillPreview.crop.x * disp.w}px" style:top="{disp.y + fillPreview.crop.y * disp.h}px" style:width="{fillPreview.crop.w * disp.w}px" style:height="{fillPreview.crop.h * disp.h}px" />
    {/if}

    {#if edit.tab !== "projection"}
      <CropOverlay {disp} bind:crop={edit.crop} onchange={() => { edit.cropPreset = "custom"; changed(); }} />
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
    {#if edit.tab === "projection"}
      <div class="hint chip">Glissez l'image pour la réorienter</div>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="turn" onpointerdown={(e) => e.stopPropagation()}>
        {#if rotated}
          <button class="btn" onclick={() => applyView({ ...edit.view, yaw: 0, pitch: 0, roll: 0 })}>Réinitialiser</button>
        {/if}
        <button class="btn icon" title="Pencher de 1° vers la gauche" aria-label="Pencher de 1° vers la gauche" onclick={() => applyView({ ...edit.view, roll: edit.view.roll - 1 })}>⟲</button>
        <button class="btn icon" title="Pencher de 1° vers la droite" aria-label="Pencher de 1° vers la droite" onclick={() => applyView({ ...edit.view, roll: edit.view.roll + 1 })}>⟳</button>
      </div>
    {/if}
    {#if lastExport}
      <div class="done" role="status">
        <div>
          <strong>Panorama enregistré</strong>
          <div class="muted small">{lastExport.width} × {lastExport.height} px · {lastExport.path.split(/[\\/]/).pop()}</div>
        </div>
        <button class="btn" onclick={() => reveal(lastExport!.path)}>Afficher dans le dossier</button>
        <button class="btn ghost" onclick={() => (doc.lastExport = null)} aria-label="Fermer">✕</button>
      </div>
    {/if}
    {#if viewBusy && busy}
      <div class="inline-busy" aria-live="polite">
        <div class="track"><div class="bar" style:transform="scaleX({Math.max(0.04, busy.progress)})"></div></div>
        <span class="chip">{busy.label} {busy.detail}</span>
      </div>
    {/if}
  </div>

  <footer>
    <div class="segmented tabs" role="tablist">
      <button role="tab" aria-selected={edit.tab === "projection"} class:on={edit.tab === "projection"} onclick={() => (edit.tab = "projection")}>Projection</button>
      <button role="tab" aria-selected={edit.tab === "crop"} class:on={edit.tab === "crop"} onclick={() => (edit.tab = "crop")}>Recadrage</button>
      <button role="tab" aria-selected={edit.tab === "export"} class:on={edit.tab === "export"} onclick={() => (edit.tab = "export")}>Exporter</button>
    </div>

    <div class="panel">
      {#if edit.tab === "projection"}
        <div class="segmented">
          {#each projections as [id, label]}
            <button aria-pressed={edit.view.projection === id} class:on={edit.view.projection === id} onclick={() => applyView({ ...edit.view, projection: id })}>{label}</button>
          {/each}
        </div>
      {:else if edit.tab === "crop"}
        <div class="segmented">
          <button aria-pressed={edit.cropPreset === "auto"} class:on={edit.cropPreset === "auto"} onclick={() => setPreset("auto")} title="Le plus grand cadre sans zone vide">Sans vide</button>
          {#if inner}
            <button aria-pressed={edit.cropPreset === "filled"} class:on={edit.cropPreset === "filled"} onclick={() => setPreset("filled")} title="Un cadre plus grand : seuls les trous au milieu de l'image sont remplis">Trous remplis</button>
          {/if}
          <button aria-pressed={edit.cropPreset === "bounds"} class:on={edit.cropPreset === "bounds"} onclick={() => setPreset("bounds")} title="Toute l'image, bords et trous remplis">Tout le contenu</button>
          <button aria-pressed={edit.cropPreset === "custom"} class:on={edit.cropPreset === "custom"} disabled>Libre</button>
        </div>
        {#if hasHoles}
          <div class="group fillbox">
            <label class="switch">
              <input type="checkbox" bind:checked={edit.fillOn} onchange={changed} />
              Remplir les zones vides
            </label>
            {#if edit.fillOn}
              <div class="segmented small">
                <button aria-pressed={edit.fillMode === "ai"} class:on={edit.fillMode === "ai"} disabled={!status?.ai_runtime} onclick={() => { edit.fillMode = "ai"; changed(); }} title={status?.ai_runtime ? "Reconstruction réaliste" : "Indisponible sur cette installation"}>IA</button>
                <button aria-pressed={edit.fillMode === "fast"} class:on={edit.fillMode === "fast"} onclick={() => { edit.fillMode = "fast"; changed(); }} title="Interpolation lisse, instantanée">Rapide</button>
              </div>
              {#if edit.fillMode === "ai" && !status?.ai_model}
                <span class="muted small">Le modèle IA (200 Mo) sera téléchargé une fois.</span>
              {:else if doc.fillPreview}
                <span class="muted small">{percent(holeShare)} % du cadre inventé · {doc.fillPreview.device}</span>
              {/if}
            {:else}
              <span class="muted small">{percent(holeShare)} % du cadre est vide</span>
            {/if}
          </div>
        {:else if inner && edit.cropPreset === "auto"}
          <span class="muted small">Un trou au milieu de l'image réduit ce cadre : « Trous remplis » le garde entier.</span>
        {/if}
      {:else}
        <div class="segmented">
          {#each [["jpeg", "JPEG"], ["png", "PNG"], ["tiff", "TIFF"]] as [id, label]}
            <button aria-pressed={edit.format === id} class:on={edit.format === id} onclick={() => (edit.format = id as Format)}>{label}</button>
          {/each}
        </div>
        {#if edit.format === "jpeg"}
          <label class="field slider">Qualité {edit.quality}<input type="range" min="60" max="100" bind:value={edit.quality} /></label>
        {/if}
        <label class="field slider" title="{mp} mégapixels">Taille {Math.round(edit.scale * 100)} % · {outW} × {outH} px<input type="range" min="0.1" max="1" step="0.05" bind:value={edit.scale} /></label>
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
    /* most views are ready before that */
    transition-delay: 600ms;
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
  .turn {
    position: absolute;
    right: var(--s-4);
    bottom: var(--s-4);
    display: flex;
    gap: var(--s-2);
  }
  .turn .btn {
    min-height: 36px;
    background: rgb(40 42 48 / 0.85);
  }
  .turn .btn:hover {
    background: var(--surface-container-highest);
  }
  .turn .icon {
    width: 36px;
  }
  .inline-busy {
    animation: fadein var(--motion-default-effects) 350ms both;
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
    bottom: calc(var(--s-4) + 48px);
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
