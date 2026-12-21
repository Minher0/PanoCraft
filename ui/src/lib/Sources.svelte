<script lang="ts">
  import { fileUrl, type LensType, type SourceSummary } from "./api";
  import type { Doc } from "./doc.svelte";

  let { doc, visible }: { doc: Doc; visible: boolean } = $props();

  const sources = $derived(doc.sources as SourceSummary);
  const choices = $derived(doc.choices);

  const isVideo = $derived(sources.kind === "video");
  const duration = $derived(sources.video?.duration ?? 0);

  // lens presets: [id, label, lens, hfov]
  type Preset = { id: string; label: string; lens: LensType; hfov: number | null; hint: string };
  const photoPresets: Preset[] = [
    { id: "auto", label: "Automatique", lens: "rectilinear", hfov: null, hint: "D'après les informations de l'appareil (EXIF)" },
    { id: "wide", label: "Ultra grand-angle", lens: "rectilinear", hfov: 100, hint: "Objectif 0,5× des smartphones" },
    { id: "fisheye", label: "Fisheye", lens: "fisheye", hfov: null, hint: "Objectif fisheye ou caméra d'action" },
  ];
  const videoPresets: Preset[] = [
    { id: "auto", label: "Automatique", lens: "rectilinear", hfov: null, hint: "Champ de vision mesuré dans la vidéo (smartphone, drone…)" },
    { id: "wide", label: "Ultra grand-angle", lens: "rectilinear", hfov: 100, hint: "Objectif 0,5× des smartphones" },
    { id: "action", label: "Caméra d'action", lens: "fisheye", hfov: 120, hint: "GoPro, Insta360… en mode large (fisheye)" },
  ];
  const presets = $derived(isVideo ? videoPresets : photoPresets);
  const preset = $derived(presets.find((p) => p.id === choices.preset) ?? presets[0]);
  let showOptions = $state(false);
  let videoEl: HTMLVideoElement | undefined = $state();

  // a video in a hidden tab must not go on playing
  $effect(() => {
    if (!visible) videoEl?.pause();
  });

  const fmt = (t: number) => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, "0")}`;

  function seek(t: number) {
    if (videoEl) videoEl.currentTime = t;
  }

  function go() {
    const { start, end, dense } = choices;
    doc.stitch({
      lens: preset.lens,
      hfov: preset.hfov,
      range: isVideo ? { start: start > 0.05 ? start : null, end: end < duration - 0.05 ? end : null } : { start: null, end: null },
      video_step: dense ? 0.3 : 0.4,
      max_frames: dense ? 110 : 80,
    });
  }
</script>

<section class="sources">
  <div class="content">
    {#if isVideo && sources.video}
      <div class="video">
        <!-- svelte-ignore a11y_media_has_caption -->
        <video bind:this={videoEl} src={fileUrl(sources.files[0])} controls preload="metadata" poster={sources.thumbs[0] ? fileUrl(sources.thumbs[0]) : undefined}></video>
        <div class="strip" aria-hidden="true">
          {#each sources.thumbs as t}
            <img src={fileUrl(t)} alt="" />
          {/each}
          <div class="sel" style:left="{(choices.start / duration) * 100}%" style:right="{100 - (choices.end / duration) * 100}%"></div>
        </div>
        <div class="range">
          <label class="field">
            Début · {fmt(choices.start)}
            <input type="range" min="0" max={duration} step="0.1" bind:value={choices.start} oninput={() => { if (choices.start > choices.end - 0.5) choices.start = Math.max(0, choices.end - 0.5); seek(choices.start); }} />
          </label>
          <label class="field">
            Fin · {fmt(choices.end)}
            <input type="range" min="0" max={duration} step="0.1" bind:value={choices.end} oninput={() => { if (choices.end < choices.start + 0.5) choices.end = Math.min(duration, choices.start + 0.5); seek(choices.end); }} />
          </label>
        </div>
        <p class="muted meta">
          {sources.video.width}×{sources.video.height} · {sources.video.fps.toFixed(0)} i/s · {fmt(duration)} — seule la partie sélectionnée est utilisée.
        </p>
      </div>
    {:else}
      <div class="grid">
        {#each sources.thumbs as t, i}
          <figure style:animation-delay="{Math.min(i, 20) * 35}ms">
            {#if t}<img src={fileUrl(t)} alt={sources.files[i]} />{:else}<div class="noimg">?</div>{/if}
          </figure>
        {/each}
      </div>
    {/if}
  </div>

  <aside>
    <h2>{isVideo ? "Vidéo" : `${sources.files.length} photos`}</h2>
    <p class="muted name" title={sources.files.join("\n")}>{sources.files.map((f) => f.split(/[\\/]/).pop()).slice(0, 3).join(", ")}{sources.files.length > 3 ? "…" : ""}</p>

    {#if sources.missing}
      <p class="lost">
        La vidéo d'origine est introuvable ({sources.files[0]}).
        {doc.outcome ? "Le panorama reste modifiable et exportable, mais ne peut pas être assemblé à nouveau." : "Remettez-la à cet endroit, ou à côté du projet, puis ouvrez-le de nouveau."}
      </p>
    {/if}
    <button class="btn primary large go" onclick={go} disabled={sources.missing}>{doc.outcome ? "Assembler à nouveau" : "Assembler le panorama"}</button>
    {#if doc.outcome}
      <button class="btn" onclick={() => (doc.screen = "editor")}>Revenir au panorama</button>
    {/if}

    <button class="disclosure" aria-expanded={showOptions} onclick={() => (showOptions = !showOptions)}>
      Options <span class="chev" class:open={showOptions}>›</span>
    </button>
    {#if showOptions}
      <div class="options">
        <div class="field">Objectif</div>
        <div class="presets">
          {#each presets as p}
            <button class="preset" aria-pressed={preset.id === p.id} class:on={preset.id === p.id} onclick={() => (choices.preset = p.id)}>
              <strong>{p.label}</strong>
              <span class="muted">{p.hint}</span>
            </button>
          {/each}
        </div>
        {#if isVideo}
          <label class="switch">
            <input type="checkbox" bind:checked={choices.dense} />
            Plus d'images (scènes difficiles, mouvements rapides)
          </label>
        {/if}
      </div>
    {/if}
    <div class="spacer"></div>
    <button class="btn ghost" onclick={() => (doc.screen = "home")}>Changer de fichiers</button>
  </aside>
</section>

<style>
  .sources {
    display: grid;
    grid-template-columns: 1fr 340px;
    height: 100%;
  }
  .content {
    min-width: 0;
    overflow: auto;
    padding: var(--s-5);
  }
  aside {
    display: flex;
    flex-direction: column;
    gap: var(--s-3);
    padding: var(--s-5);
    border-left: 1px solid var(--outline-variant);
    background: var(--surface-container-low);
    overflow: auto;
  }
  h2 {
    font-size: 22px;
  }
  .name {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .lost {
    margin: 0;
    padding: var(--s-3) var(--s-4);
    border-radius: var(--r-m);
    background: var(--error-container);
    color: var(--error);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .go {
    margin: var(--s-3) 0;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: var(--s-3);
  }
  figure {
    margin: 0;
    aspect-ratio: 4 / 3;
    border-radius: var(--r-s);
    overflow: hidden;
    background: var(--surface-container);
    animation: enter var(--motion-slow-spatial) both;
  }
  figure img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .noimg {
    display: grid;
    place-items: center;
    height: 100%;
    color: var(--on-surface-variant);
  }
  @keyframes enter {
    from {
      opacity: 0;
      transform: translateY(24px) scale(0.96);
    }
  }
  .video {
    display: grid;
    gap: var(--s-4);
    max-width: 1100px;
    margin: 0 auto;
  }
  video {
    width: 100%;
    max-height: 56vh;
    border-radius: var(--r-l);
    background: #000;
  }
  .strip {
    position: relative;
    display: flex;
    height: 56px;
    border-radius: var(--r-s);
    overflow: hidden;
  }
  .strip img {
    flex: 1;
    min-width: 0;
    object-fit: cover;
    opacity: 0.45;
  }
  .sel {
    position: absolute;
    top: 0;
    bottom: 0;
    border: 2px solid var(--primary);
    border-radius: var(--r-s);
    box-shadow: 0 0 0 999px rgb(0 0 0 / 0.35);
    background: rgb(156 194 255 / 0.12);
  }
  .range {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--s-5);
  }
  .meta {
    margin: 0;
    font-size: 13px;
  }
  .disclosure {
    display: flex;
    justify-content: space-between;
    align-items: center;
    min-height: 40px;
    padding: 0 var(--s-2);
    border: 0;
    border-radius: var(--r-s);
    background: none;
    color: var(--on-surface-variant);
    font-weight: 600;
    cursor: pointer;
  }
  .disclosure:hover {
    background: var(--state-hover);
  }
  .chev {
    display: inline-block;
    transition: transform var(--motion-fast-spatial);
  }
  .chev.open {
    transform: rotate(90deg);
  }
  .options {
    display: grid;
    gap: var(--s-3);
    animation: enter var(--motion-default-spatial) both;
  }
  .presets {
    display: grid;
    gap: var(--s-2);
  }
  .preset {
    display: grid;
    gap: 2px;
    text-align: left;
    padding: var(--s-3) var(--s-4);
    border: 1px solid var(--outline-variant);
    border-radius: var(--r-m);
    background: transparent;
    cursor: pointer;
    transition:
      background-color var(--motion-default-effects),
      border-color var(--motion-default-effects);
  }
  .preset span {
    font-size: 12px;
  }
  .preset:hover {
    background: var(--state-hover);
  }
  .preset.on {
    border-color: transparent;
    background: var(--primary-container);
    color: var(--on-primary-container);
  }
  .preset.on span {
    color: var(--on-primary-container);
    opacity: 0.8;
  }
  .spacer {
    flex: 1;
  }
  @media (max-width: 960px) {
    .sources {
      grid-template-columns: 1fr 300px;
    }
  }
</style>
