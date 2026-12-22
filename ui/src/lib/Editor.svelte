<script lang="ts">
  import { untrack } from "svelte";
  import { api, fileUrl, inTauri, phoneApi, pickSave, type AppStatus, type FillMode, type NRect, type Preview, type Projection, type View } from "./api";
  import CropOverlay from "./CropOverlay.svelte";
  import ExportPanel from "./ExportPanel.svelte";
  import Icon from "./Icon.svelte";
  import { drop, pop } from "./motion";
  import { layout, phone } from "./phone.svelte";
  import Palette from "./Palette.svelte";
  import Segmented from "./Segmented.svelte";
  import Sheet from "./Sheet.svelte";
  import { fileName, type CropPreset, type Doc, type Edit } from "./doc.svelte";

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
  let shown = $state.raw<Picture>(untrack(() => pictureOf(preview)));
  let incoming = $state.raw<Picture | null>(null);
  $effect(() => {
    if (preview.path !== untrack(() => shown.path)) incoming = pictureOf(preview);
  });

  // --- place of the picture ----------------------------------------------------
  const inset = $derived.by(() => {
    void [stageW, stageH];
    const px = (side: string) => parseFloat(getComputedStyle(document.documentElement).getPropertyValue(`--safe-${side}`)) || 0;
    return { top: px("top"), bottom: px("bottom") };
  });
  /** What the export will contain is shown: frame and filling. */
  const framed = $derived(edit.tab === "crop" || doc.exporting);
  const wrapH = $derived(info.is360 && (edit.view.projection === "auto" || edit.view.projection === "cylindrical" || edit.view.projection === "spherical"));
  let stageW = $state(0);
  let stageH = $state(0);
  let paletteH = $state(0);
  // Between the bar and the palette. A panorama that goes all the way round has
  // no sides: it runs from one edge of the window to the other.
  const disp = $derived.by(() => {
    const side = framed ? 28 : wrapH ? 0 : 20;
    const top = (framed ? 80 : 68) + inset.top;
    const bottom = paletteH + (framed ? 44 : 32) + inset.bottom;
    const aw = Math.max(1, stageW - 2 * side);
    const ah = Math.max(1, stageH - top - bottom);
    const s = Math.min(aw / shown.w, ah / shown.h);
    const w = shown.w * s;
    const h = shown.h * s;
    return { x: (stageW - w) / 2, y: top + (ah - h) / 2, w, h };
  });

  // From one screen to the other the picture moves and grows, from where it is.
  let canvas: HTMLDivElement | undefined = $state();
  let before: { disp: typeof disp; framed: boolean } | null = null;
  let moving: Animation | null = null;
  $effect.pre(() => {
    const next = { disp, framed };
    const old = before;
    before = next;
    if (!old || old.framed === next.framed || !canvas || !stageW) return;
    const style = getComputedStyle(document.documentElement);
    const m = new DOMMatrix(getComputedStyle(canvas).transform);
    const k = (m.a * old.disp.w) / disp.w;
    const x = m.e + m.a * old.disp.x - k * disp.x;
    const y = m.f + m.a * old.disp.y - k * disp.y;
    moving?.cancel();
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    moving = canvas.animate([{ transform: `matrix(${k},0,0,${k},${x},${y})` }, { transform: "none" }], { duration: 430, easing: style.getPropertyValue("--spring-z08").trim() });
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
    )
      .filter((p) => p[2])
      .map(([id, label]) => ({ id, label })),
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

  // --- two fingers: a closer look -------------------------------------------------
  // (only a look: neither the view nor the frame change)
  let zoom = $state.raw({ k: 1, x: 0, y: 0 });
  let settling = $state(false);
  const fingers = new Map<number, { x: number; y: number }>();
  let pinch = $state.raw<{ gap: number; k: number; px: number; py: number } | null>(null);
  let tap = { at: 0, x: 0, y: 0 };

  const middle = () => {
    const [a, b] = [...fingers.values()];
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, gap: Math.max(20, Math.hypot(a.x - b.x, a.y - b.y)) };
  };
  /** The picture never leaves the middle of the screen. */
  function held(z: typeof zoom): typeof zoom {
    const k = Math.min(8, Math.max(1, z.k));
    const keep = (t: number, at: number, size: number, room: number) => Math.min(room / 2 - k * at, Math.max(room / 2 - k * (at + size), t));
    return k === 1 ? { k: 1, x: 0, y: 0 } : { k, x: keep(z.x, disp.x, disp.w, stageW), y: keep(z.y, disp.y, disp.h, stageH) };
  }
  function settle(z: typeof zoom) {
    settling = true;
    zoom = held(z);
  }
  // On an upright phone a whole turn is a thin ribbon: it is first shown large,
  // and turns under the finger. Its frame is always shown whole.
  const large = $derived(phone && layout.narrow && wrapH && !framed);
  $effect(() => {
    if (!stageW || !paletteH) return;
    const room = stageH - paletteH - 100;
    const look = large;
    untrack(() => {
      if (pinch) return;
      const k = look ? Math.min(6, (0.72 * room) / disp.h) : 1;
      settle(k > 1.15 ? { k, x: (stageW / 2) * (1 - k), y: (disp.y + disp.h / 2) * (1 - k) } : { k: 1, x: 0, y: 0 });
    });
  });
  function fingerDown(e: PointerEvent) {
    if (e.pointerType !== "touch" || busy?.modal) return;
    fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (fingers.size !== 2) return;
    // what the first finger had begun is dropped
    if (dragStart) {
      dragStart = null;
      moved = { ...counted };
    }
    settling = false;
    const m = middle();
    pinch = { gap: m.gap, k: zoom.k, px: (m.x - zoom.x) / zoom.k, py: (m.y - zoom.y) / zoom.k };
  }
  function fingerMove(e: PointerEvent) {
    if (!fingers.has(e.pointerId)) return;
    fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (!pinch || fingers.size < 2) return;
    const m = middle();
    const k = Math.min(10, Math.max(0.7, (pinch.k * m.gap) / pinch.gap));
    // the point between the fingers stays between them
    zoom = { k, x: m.x - k * pinch.px, y: m.y - k * pinch.py };
  }
  function fingerUp(e: PointerEvent) {
    if (!fingers.delete(e.pointerId)) return;
    if (pinch) {
      if (!fingers.size) pinch = null;
      settle(zoom);
      return;
    }
    // two taps at the same place: as high as the room allows, then back
    const again = e.timeStamp - tap.at < 300 && Math.hypot(e.clientX - tap.x, e.clientY - tap.y) < 24;
    tap = { at: again ? 0 : e.timeStamp, x: e.clientX, y: e.clientY };
    if (!again) return;
    const k = Math.max(2, Math.min(6, (stageH - paletteH - 120) / disp.h));
    settle(zoom.k > (large ? 1.8 : 1.05) ? { k: 1, x: 0, y: 0 } : { k, x: e.clientX * (1 - k), y: e.clientY * (1 - k) });
  }

  // --- drag to re-orient -------------------------------------------------------
  /** All the drags since the start, and those already counted in the view asked. */
  let moved = $state<Shift>({ dx: 0, dy: 0 });
  let counted: Shift = { dx: 0, dy: 0 };
  /** What the picture on screen does not contain yet. */
  const drag = $derived({ dx: moved.dx - shown.at.dx, dy: moved.dy - shown.at.dy });
  let dragStart = $state<{ x: number; y: number; id: number } | null>(null);

  function down(e: PointerEvent) {
    if (framed || busy?.modal || e.button !== 0 || pinch) return;
    dragStart = { x: e.clientX - moved.dx * zoom.k, y: e.clientY - moved.dy * zoom.k, id: e.pointerId };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (!dragStart || e.pointerId !== dragStart.id) return;
    moved = { dx: (e.clientX - dragStart.x) / zoom.k, dy: (e.clientY - dragStart.y) / zoom.k };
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
    if (framed || busy?.modal) return;
    const step: Record<string, [number, number]> = { ArrowLeft: [-5, 0], ArrowRight: [5, 0], ArrowUp: [0, 5], ArrowDown: [0, -5] };
    const d = step[e.key];
    if (!d) return;
    e.preventDefault();
    applyView({ ...edit.view, yaw: edit.view.yaw + d[0], pitch: Math.max(-90, Math.min(90, edit.view.pitch + d[1])) });
  }
  /** The picture just replaced, fading over the new one when its shape changed. */
  let ghost = $state.raw<{ path: string; disp: typeof disp } | null>(null);
  function swapped() {
    if (!incoming) return;
    // (after a drag nothing must be seen: the new picture is the one on screen)
    if (Math.abs(incoming.w / incoming.h - shown.w / shown.h) > 0.01) ghost = { path: shown.path, disp };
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
  const percent = (v: number) => (v < 0.01 ? "Moins de 1" : String(Math.round(v * 100)));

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
  // the framed picture is shown filled (also in a project just opened)
  $effect(() => {
    if (framed) untrack(() => { if (!doc.fillPreview) refreshFill(); });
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
  const cropW = $derived(Math.round(fullSize[0] * edit.crop.w));
  const cropH = $derived(Math.round(fullSize[1] * edit.crop.h));

  async function doExport() {
    const { format, quality, scale } = edit;
    const ext = format === "jpeg" ? "jpg" : format === "png" ? "png" : "tif";
    const name = `${doc.baseName}_panorama.${ext}`;
    const path = phone ? await phoneApi.exportPath(name) : await pickSave("Enregistrer le panorama", name, format.toUpperCase(), ext);
    if (!path) return;
    doc.exporting = false;
    doc.lastExport = null;
    const fill: FillMode = fillActive ? edit.fillMode : "none";
    const crop = $state.snapshot(edit.crop);
    const r = await doc.run("Rendu en pleine résolution…", () => api.export(doc.id, { path, format, jpeg_quality: quality, scale, crop, fill }), { plan: fill === "none" ? "export" : "exportFill" });
    if (r) {
      try {
        doc.lastExport = phone ? { ...r, uri: (await phoneApi.publish(r.path)).uri } : r;
      } catch (e) {
        doc.error = String(e);
      }
      if (fill === "ai" && status && !status.ai_model) onStatus({ ...status, ai_model: true });
    }
  }

  async function saveHugin() {
    const p = await pickSave("Projet Hugin", `${doc.baseName}.pto`, "Projet Hugin", "pto");
    if (p) await doc.run("Enregistrement du projet…", () => api.saveHuginProject(doc.id, p), { cancellable: false });
  }

  const see = (uri: string, share: boolean) => phoneApi.show(uri, share).catch((e) => (doc.error = String(e)));
  async function reveal(path: string) {
    if (!inTauri) return;
    const { revealItemInDir } = await import("@tauri-apps/plugin-opener");
    revealItemInDir(path);
  }

  const projName = (n: number) => ({ 0: "plane", 1: "cylindrique", 2: "sphérique", 4: "stéréographique", 5: "Mercator", 12: "Panini" })[n] ?? `projection ${n}`;
  const MODES = [{ id: "projection", label: "Projection" }, { id: "crop", label: "Recadrage" }] as const;
  const FRAMES = $derived([
    { id: "auto" as const, label: "Sans vide", title: "Le plus grand cadre sans zone vide" },
    ...(inner ? [{ id: "filled" as const, label: "Trous remplis", title: "Un cadre plus grand : seuls les trous au milieu de l'image sont remplis" }] : []),
    { id: "bounds" as const, label: "Tout le contenu", title: "Toute l'image, bords et trous remplis" },
  ]);
  const FILLS = $derived([
    { id: "ai" as const, label: "IA", disabled: !status?.ai_runtime, title: status?.ai_runtime ? "Reconstruction réaliste" : "Indisponible sur cette installation" },
    { id: "fast" as const, label: "Rapide", title: "Interpolation lisse, instantanée" },
  ]);
  const tilt = (by: number) => applyView({ ...edit.view, roll: edit.view.roll + by });
  const angle = $derived(`${edit.view.roll > 0 ? "+" : edit.view.roll < 0 ? "−" : ""}${Math.abs(Math.round(edit.view.roll))}°`);
</script>

<section class="editor">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="stage" bind:clientWidth={stageW} bind:clientHeight={stageH} class:dragging={!!dragStart} class:grab={!framed} onpointerdowncapture={fingerDown} onpointermovecapture={fingerMove} onpointerupcapture={fingerUp} onpointercancelcapture={fingerUp} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} onkeydown={keys} role="application" tabindex="0" aria-label="Aperçu du panorama (flèches pour le réorienter)">
    <div class="zoom" class:settling style:transform={zoom.k === 1 && !zoom.x && !zoom.y ? undefined : `translate(${zoom.x}px, ${zoom.y}px) scale(${zoom.k})`} style:--z={zoom.k}>
    <div class="canvas" bind:this={canvas}>
      <div class="pano" class:wrap={wrapH} class:round={!wrapH || framed} style:left="{disp.x}px" style:top="{disp.y}px" style:width="{disp.w}px" style:height="{disp.h}px" style:--img="url('{fileUrl(shown.path)}')" style:--dx="{drag.dx}px" style:--dy="{drag.dy}px" class:dim={viewBusy}></div>
      {#if ghost}
        <img class="ghost" src={fileUrl(ghost.path)} alt="" style:left="{ghost.disp.x}px" style:top="{ghost.disp.y}px" style:width="{ghost.disp.w}px" style:height="{ghost.disp.h}px" onanimationend={() => (ghost = null)} />
      {/if}
      {#if fillActive && doc.fillPreview && framed}
        {@const fillPreview = doc.fillPreview}
        <img class="fill" src={fileUrl(fillPreview.path)} alt="" style:left="{disp.x + fillPreview.crop.x * disp.w}px" style:top="{disp.y + fillPreview.crop.y * disp.h}px" style:width="{fillPreview.crop.w * disp.w}px" style:height="{fillPreview.crop.h * disp.h}px" />
      {/if}
      {#if framed}
        <CropOverlay {disp} zoom={zoom.k} pinching={!!pinch} fixed={doc.exporting} bind:crop={edit.crop} onchange={() => { edit.cropPreset = "custom"; changed(); }} />
      {/if}
    </div>
    </div>
    {#if incoming}
      <img class="loader" src={fileUrl(incoming.path)} alt="" onload={swapped} onerror={swapped} />
    {/if}
  </div>

  <Palette bind:height={paletteH} progress={viewBusy && busy ? busy.progress : null}>
    {#snippet controls()}
      <div class="modes"><Segmented tabs fill={layout.narrow} label="Réglages du panorama" options={[...MODES]} value={edit.tab} onpick={(id) => (edit.tab = id)} /></div>
      <span class="rule" aria-hidden="true"></span>
      {#if edit.tab === "projection"}
        <Segmented label="Projection" options={projections} value={edit.view.projection} onpick={(id) => applyView({ ...edit.view, projection: id })} />
        <div class="tilt" role="group" aria-label="Inclinaison">
          {#if layout.narrow}<span class="what">Inclinaison</span>{/if}
          <button class="btn icon plain" title="Pencher de 1° vers la gauche" aria-label="Pencher de 1° vers la gauche" onclick={() => tilt(-1)}><Icon name="left" /></button>
          <span class="num" title="Inclinaison">{angle}</span>
          <button class="btn icon plain" title="Pencher de 1° vers la droite" aria-label="Pencher de 1° vers la droite" onclick={() => tilt(1)}><Icon name="right" /></button>
        </div>
      {:else}
        <Segmented fill={layout.narrow} label="Cadre" options={FRAMES} value={edit.cropPreset === "custom" ? null : edit.cropPreset} onpick={setPreset} />
        {#if hasHoles}
          <div class="filling">
            <label class="switch">
              <input type="checkbox" bind:checked={edit.fillOn} onchange={changed} />
              Remplir le vide
            </label>
            {#if edit.fillOn}
              <Segmented label="Méthode de remplissage" options={FILLS} value={edit.fillMode === "none" ? null : edit.fillMode} onpick={(id) => { edit.fillMode = id; changed(); }} />
            {/if}
          </div>
        {/if}
      {/if}
    {/snippet}
    {#snippet caption()}
      {#if viewBusy && busy}
        <span class="inline-busy num" aria-live="polite">{busy.label} {busy.detail}</span>
      {:else if edit.tab === "projection"}
        <span class="facts">
          {info.is360 ? (info.full_sphere ? "Sphère 360°" : "360°") : `${Math.round(info.hfov)}° × ${Math.round(info.vfov)}°`} · {projName(info.projection)} · {info.used_images.length} images
          {#if info.approx_images?.length}
            <span class="warn" title="Images floues ou sans détail commun : placées d'après le mouvement de la caméra, des raccords peuvent se voir"><Icon name="warn" size={14} />{info.approx_images.length} placée{info.approx_images.length > 1 ? "s" : ""} d'après le mouvement</span>
          {/if}
          {#if info.unconnected_images.length}
            <span class="warn" title="Ces images ne recouvrent pas les autres et ont été écartées"><Icon name="warn" size={14} />{info.unconnected_images.length} écartée{info.unconnected_images.length > 1 ? "s" : ""}, sans lien avec les autres</span>
          {/if}
        </span>
      {:else}
        <span class="facts num">
          {#if fullSize[0]}{cropW} × {cropH} px ·{/if}
          {#if !hasHoles}
            {inner && edit.cropPreset === "auto" ? "un trou au milieu de l'image réduit ce cadre, « Trous remplis » le garde entier" : "aucune zone vide"}
          {:else if !edit.fillOn}
            {percent(holeShare).toLowerCase()} % du cadre est vide
          {:else if edit.fillMode === "ai" && !status?.ai_model}
            le modèle IA (200 Mo) sera téléchargé une seule fois
          {:else}
            {percent(holeShare).toLowerCase()} % du cadre est inventé{doc.fillPreview ? ` · ${doc.fillPreview.device}` : ""}
          {/if}
        </span>
      {/if}
      {#if edit.tab === "projection"}
        {#if rotated}
          <button class="btn plain reset" onclick={() => applyView({ ...edit.view, yaw: 0, pitch: 0, roll: 0 })}>Réinitialiser l'orientation</button>
        {:else}
          <span>{phone ? "Glissez pour réorienter, pincez pour zoomer" : "Glissez l'image pour la réorienter"}</span>
        {/if}
      {/if}
    {/snippet}
  </Palette>

  {#if doc.exporting && phone}
    <Sheet label="Exporter le panorama" onclose={() => (doc.exporting = false)}>
      <ExportPanel bare {edit} {fullSize} busy={!!busy} onExport={doExport} onHugin={saveHugin} onClose={() => {}} />
    </Sheet>
  {:else if doc.exporting}
    <div class="corner" transition:pop>
      <ExportPanel {edit} {fullSize} busy={!!busy} onExport={doExport} onHugin={saveHugin} onClose={() => (doc.exporting = false)} />
    </div>
  {:else if doc.lastExport}
    {@const done = doc.lastExport}
    <div class="corner" transition:drop>
      <div class="done glass" role="status">
        <span class="ok"><Icon name="check" size={16} /></span>
        <div class="told">
          <strong>Panorama exporté</strong>
          <span class="quiet" title={done.path}>{done.uri ? "Dans la galerie, album PanoCraft" : fileName(done.path)}</span>
          <span class="quiet num">{done.width} × {done.height} px</span>
        </div>
        <button class="btn icon plain" onclick={() => (doc.lastExport = null)} title="Fermer" aria-label="Fermer"><Icon name="close" size={16} /></button>
        {#if done.uri}
          <div class="show two"><button class="btn" onclick={() => see(done.uri!, false)}>Ouvrir</button><button class="btn" onclick={() => see(done.uri!, true)}>Partager</button></div>
        {:else}
          <button class="btn show" onclick={() => reveal(done.path)}>Afficher dans le dossier</button>
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .editor {
    position: relative;
    height: 100%;
  }
  .stage {
    position: absolute;
    inset: 0;
    overflow: hidden;
    background: var(--stage);
    touch-action: none;
  }
  .stage.grab {
    cursor: grab;
  }
  .stage.dragging {
    cursor: grabbing;
  }
  .zoom {
    position: absolute;
    inset: 0;
    transform-origin: 0 0;
  }
  .zoom.settling {
    transition: transform var(--motion-default-spatial);
  }
  .canvas {
    position: absolute;
    inset: 0;
    transform-origin: 0 0;
  }
  .pano {
    position: absolute;
    /* checkerboard shows empty (transparent) areas */
    background:
      var(--img) center / 100% 100% no-repeat,
      repeating-conic-gradient(var(--check-a) 0% 25%, var(--check-b) 0% 50%) 0 0 / 16px 16px;
    transform: translate(var(--dx), var(--dy));
    transition: filter var(--motion-default-effects);
  }
  .pano.round {
    border-radius: 4px;
  }
  .pano.wrap {
    /* a 360° panorama scrolls endlessly sideways */
    transform: translate(0, var(--dy));
    background:
      var(--img) calc(var(--dx)) 0 / 100% 100% repeat-x,
      repeating-conic-gradient(var(--check-a) 0% 25%, var(--check-b) 0% 50%) 0 0 / 16px 16px;
  }
  .pano.dim {
    filter: saturate(0.6) brightness(0.85);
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
  .fill,
  .ghost {
    position: absolute;
    pointer-events: none;
  }
  .fill {
    animation: appear var(--motion-slow-effects) both;
  }
  .ghost {
    animation: appear var(--motion-default-effects) reverse both;
  }
  @keyframes appear {
    from {
      opacity: 0;
    }
  }
  .rule {
    width: 1px;
    height: 20px;
    background: var(--line);
  }
  .tilt {
    display: flex;
    align-items: center;
    margin-left: auto;
  }
  .tilt .num {
    min-width: 30px;
    text-align: center;
    font-weight: 600;
  }
  .filling {
    display: flex;
    align-items: center;
    gap: var(--s-3);
    margin-left: auto;
  }
  .facts {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .warn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    margin-left: var(--s-3);
    color: var(--warn);
    font-weight: 600;
    vertical-align: bottom;
  }
  .inline-busy {
    animation: appear var(--motion-default-effects) 350ms both;
  }
  .reset {
    min-height: 26px;
    margin-right: -6px;
    padding: 0 10px;
    color: var(--text);
    font-size: 12px;
  }
  /* under the button they come from */
  .corner {
    position: absolute;
    top: var(--bar);
    right: var(--s-4);
    transform-origin: calc(100% - 48px) 0;
    z-index: 15;
  }
  .done {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--s-3);
    width: 300px;
    padding: var(--s-3);
    border-radius: var(--r-panel);
  }
  .ok {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 50%;
    background: var(--accent);
    color: var(--on-accent);
  }
  .told {
    display: grid;
  }
  .told span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .show {
    grid-column: 1 / -1;
  }
  .two {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--s-2);
  }
  .modes {
    flex-shrink: 0;
  }
  @media (max-width: 699px) {
    /* the screens at the bottom, what they hold above */
    .modes {
      display: block;
      order: 3;
    }
    .tilt {
      gap: var(--s-1);
      margin-left: 0;
      padding-left: 6px;
    }
    .what {
      flex: 1;
      font-weight: 600;
    }
    .filling {
      margin-left: 0;
      flex-wrap: wrap;
      justify-content: space-between;
      padding-left: 6px;
    }
    .corner {
      right: 12px;
      left: 12px;
    }
    .done {
      width: auto;
    }
  }
</style>
