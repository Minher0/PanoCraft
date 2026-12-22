<script lang="ts">
  import { fileUrl, type SourceSummary } from "./api";
  import { clock, fileName, LENSES, type Doc } from "./doc.svelte";
  import Icon from "./Icon.svelte";
  import Palette from "./Palette.svelte";
  import { layout } from "./phone.svelte";
  import Segmented from "./Segmented.svelte";
  import Trim from "./Trim.svelte";

  let { doc, visible, onassemble }: { doc: Doc; visible: boolean; onassemble?: () => void } = $props();

  const sources = $derived(doc.sources as SourceSummary);
  const choices = $derived(doc.choices);
  const video = $derived(sources.kind === "video" ? sources.video : null);

  let el: HTMLVideoElement | undefined = $state();
  let playing = $state(false);
  let time = $state(0);
  let bottom = $state(0);

  // a video in a hidden tab must not go on playing
  $effect(() => {
    if (!visible) el?.pause();
  });
  // the playhead follows the picture, and stops at the end of the chosen part
  $effect(() => {
    if (!playing || !el) return;
    let frame = 0;
    const tick = () => {
      time = el!.currentTime;
      if (time >= choices.end) el!.pause();
      else frame = requestAnimationFrame(tick);
    };
    tick();
    return () => cancelAnimationFrame(frame);
  });

  function seek(t: number) {
    time = t;
    if (el) {
      el.pause();
      el.currentTime = t;
    }
  }
  function play() {
    if (!el) return;
    if (!el.paused) return el.pause();
    if (time < choices.start || time >= choices.end - 0.1) el.currentTime = choices.start;
    void el.play().catch(() => {});
  }

</script>

<section class="sources" style:--bottom="calc({bottom + 16}px + var(--safe-bottom))">
  {#if video}
    <div class="video">
      <div class="screen" style:--ratio={video.width / video.height}>
        {#if sources.missing}
          {#if sources.thumbs[0]}<img src={fileUrl(sources.thumbs[0])} alt="" />{/if}
          <div class="lost">
            <h2>La vidéo d'origine est introuvable</h2>
            <p class="path">{sources.files[0]}</p>
            <p>{doc.outcome ? "Le panorama reste modifiable et exportable, mais il ne peut pas être assemblé à nouveau." : "Remettez-la à cet endroit, ou à côté du projet, puis ouvrez-le de nouveau."}</p>
          </div>
        {:else}
          <!-- svelte-ignore a11y_media_has_caption, a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
          <video bind:this={el} src={fileUrl(sources.files[0])} muted playsinline preload="metadata" poster={sources.thumbs[0] ? fileUrl(sources.thumbs[0]) : undefined} onclick={play} onplay={() => (playing = true)} onpause={() => (playing = false)}></video>
        {/if}
      </div>
      <div class="cut">
        <button class="btn icon play" onclick={play} disabled={sources.missing} title={playing ? "Pause" : "Lire la partie choisie"} aria-label={playing ? "Pause" : "Lire la partie choisie"}><Icon name={playing ? "pause" : "play"} /></button>
        <div class="film"><Trim thumbs={sources.thumbs} duration={video.duration} bind:start={choices.start} bind:end={choices.end} {time} onseek={seek} /></div>
        <span class="num span">{clock(choices.start)} – {clock(choices.end)}</span>
      </div>
    </div>
  {:else}
    <div class="photos">
      {#each sources.thumbs as t, i}
        <figure title={fileName(sources.files[i])} style:animation-delay="{Math.min(i, 12) * 45}ms">
          {#if t}<img src={fileUrl(t)} alt={fileName(sources.files[i])} />{:else}<span class="quiet">{fileName(sources.files[i])}</span>{/if}
        </figure>
      {/each}
    </div>
  {/if}

  <!-- on a phone the next step is under the thumb -->
  {#snippet assemble()}
    <button class="btn primary large go" onclick={onassemble} disabled={sources.missing || !!doc.busy?.modal}>{doc.outcome ? "Assembler à nouveau" : "Assembler"}</button>
  {/snippet}
  <Palette bind:height={bottom} action={onassemble ? assemble : undefined}>
    {#snippet controls()}
      <span class="name">Objectif</span>
      <Segmented fill={layout.narrow} label="Objectif" options={LENSES[sources.kind]} value={doc.lens.id} onpick={(id) => (choices.preset = id)} />
      {#if video}
        <label class="switch more" title="Pour les scènes difficiles et les mouvements rapides ; l'assemblage dure plus longtemps">
          <input type="checkbox" bind:checked={choices.dense} />
          Plus d'images
        </label>
      {/if}
    {/snippet}
    {#snippet caption()}
      <span>{doc.lens.hint}</span>
      <span class="num">
        {#if video}{video.width} × {video.height} · {video.fps.toFixed(0)} i/s · {clock(video.duration)}
        {:else}{sources.files.length} photo{sources.files.length > 1 ? "s" : ""}{/if}
      </span>
    {/snippet}
  </Palette>
</section>

<style>
  .sources {
    position: relative;
    height: 100%;
  }
  .video {
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto;
    gap: var(--s-4);
    height: 100%;
    padding: var(--bar) var(--s-4) calc(var(--bottom) + var(--s-5));
  }
  .screen {
    container-type: size;
    position: relative;
    display: grid;
    place-items: center;
    min-height: 0;
  }
  video,
  .screen img {
    width: min(100cqw, 100cqh * var(--ratio));
    aspect-ratio: var(--ratio);
    object-fit: contain;
    border-radius: var(--r-control);
    background: var(--well);
  }
  .screen img {
    opacity: 0.25;
  }
  .lost {
    position: absolute;
    display: grid;
    gap: var(--s-2);
    max-width: 520px;
    padding: var(--s-5);
    border-radius: var(--r-panel);
    background: var(--sheet);
    text-align: center;
    user-select: text;
  }
  .lost h2 {
    font-size: 17px;
  }
  .path {
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .cut {
    display: flex;
    align-items: center;
    gap: var(--s-3);
    width: 100%;
    max-width: 900px;
    margin: 0 auto;
  }
  .film {
    flex: 1;
    min-width: 0;
  }
  .span {
    min-width: 96px;
    text-align: right;
    white-space: nowrap;
  }
  .photos {
    display: flex;
    flex-wrap: wrap;
    align-content: flex-start;
    gap: 6px;
    height: 100%;
    padding: var(--bar) var(--s-4) calc(var(--bottom) + var(--s-5));
    overflow: auto;
    /* pictures fade out under the bar instead of being cut by a band */
    mask-image: linear-gradient(to bottom, transparent 0, #000 var(--bar));
  }
  .photos::after {
    content: "";
    flex: 1000 0 0;
  }
  figure {
    flex: 1 1 auto;
    display: grid;
    place-items: center;
    height: clamp(120px, 22vh, 200px);
    margin: 0;
    border-radius: 6px;
    overflow: hidden;
    background: var(--well);
    animation: enter var(--motion-slow-spatial) both;
  }
  figure img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  figure span {
    padding: var(--s-4);
  }
  @keyframes enter {
    from {
      opacity: 0;
      transform: translateY(24px) scale(0.96);
    }
  }
  @media (max-width: 699px) {
    .cut {
      flex-wrap: wrap;
      justify-content: center;
    }
    .film {
      flex: 1 0 100%;
    }
    .play {
      order: 1;
    }
    .span {
      order: 2;
      min-width: 0;
    }
    .photos {
      padding-inline: 8px;
    }
    figure {
      height: 110px;
    }
  }
  .name {
    padding-left: 6px;
    margin-right: -4px;
    font-weight: 600;
  }
  .more {
    margin-left: auto;
    padding-right: 6px;
  }
  @media (max-width: 699px) {
    .more {
      justify-content: space-between;
      flex-direction: row-reverse;
      margin-left: 0;
      padding: 0 6px;
    }
  }
</style>
