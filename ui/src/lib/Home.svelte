<script lang="ts">
  import { inTauri, type AppStatus } from "./api";

  let { status, dragOver, onOpen }: { status: AppStatus | null; dragOver: boolean; onOpen: (paths: string[]) => void } = $props();

  const missing = $derived(status ? status.tools.filter((t) => !t.found).map((t) => t.name) : []);

  async function choose() {
    if (!inTauri) return onOpen([]);
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({
      multiple: true,
      title: "Photos ou vidéo à assembler",
      filters: [
        { name: "Photos et vidéos", extensions: ["jpg", "jpeg", "png", "tif", "tiff", "mp4", "mov", "m4v", "avi", "mkv", "webm", "mts", "m2ts", "3gp", "wmv"] },
        { name: "Tous les fichiers", extensions: ["*"] },
      ],
    });
    if (r) onOpen(Array.isArray(r) ? r : [r]);
  }
</script>

<section class="home">
  <button class="drop" class:over={dragOver} onclick={choose}>
    <svg class="art" viewBox="0 0 220 90" aria-hidden="true">
      <defs>
        <linearGradient id="g" x1="0" x2="1">
          <stop offset="0" stop-color="#5aa8ff" />
          <stop offset="1" stop-color="#f0a35e" />
        </linearGradient>
      </defs>
      <path d="M10 70 Q110 20 210 70" fill="none" stroke="url(#g)" stroke-width="6" stroke-linecap="round" />
      {#each [0, 1, 2, 3] as i}
        <rect x={22 + i * 46} y={44 - Math.sin(((i + 0.5) / 4) * Math.PI) * 22} width="40" height="30" rx="6" fill="none" stroke="currentColor" stroke-opacity="0.55" stroke-width="2" />
      {/each}
    </svg>
    <h1>Glissez vos photos ou une vidéo</h1>
    <p class="muted">JPEG, PNG, TIFF · MP4, MOV… · un dossier fonctionne aussi</p>
    <span class="btn primary large">Choisir des fichiers</span>
  </button>

  <div class="tips muted">
    <div><strong>Photos</strong> faites en tournant sur vous-même, avec ~30 % de recouvrement.</div>
    <div><strong>Vidéo</strong> : balayez lentement la scène — PanoCraft choisit les meilleures images.</div>
    <div><strong>360°</strong> : plusieurs rangées (horizon, haut, bas) donnent une sphère complète.</div>
  </div>

  {#if missing.length}
    <div class="warn" role="alert">
      Moteur incomplet : {missing.join(", ")} introuvable(s). Un antivirus l'a peut-être mis en quarantaine :
      autorisez-le dans Sécurité Windows › Protection contre les virus › Historique de protection, puis réinstallez PanoCraft.
    </div>
  {/if}
  {#if status}
    <div class="version muted">PanoCraft {status.version} · moteur Hugin</div>
  {/if}
</section>

<style>
  .home {
    height: 100%;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: var(--s-5);
    padding: var(--s-6);
  }
  .drop {
    display: grid;
    justify-items: center;
    gap: var(--s-3);
    width: min(760px, 86vw);
    padding: var(--s-7) var(--s-6);
    border: 2px dashed var(--outline);
    border-radius: var(--r-xl);
    background: var(--surface-container-low);
    cursor: pointer;
    transition:
      border-color var(--motion-default-effects),
      background-color var(--motion-default-effects),
      transform var(--motion-default-spatial);
  }
  .drop:hover {
    border-color: var(--on-surface-variant);
    background: var(--surface-container);
  }
  .drop.over {
    border-color: var(--primary);
    background: var(--primary-container);
    transform: scale(1.015);
  }
  .art {
    width: 220px;
    height: 90px;
    color: var(--on-surface);
    margin-bottom: var(--s-2);
  }
  h1 {
    font-size: 26px;
    font-weight: 700;
  }
  p {
    margin: 0 0 var(--s-4);
  }
  .tips {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--s-5);
    width: min(760px, 86vw);
    font-size: 13px;
  }
  .tips strong {
    color: var(--on-surface);
  }
  .warn {
    padding: var(--s-3) var(--s-5);
    border-radius: var(--r-m);
    background: var(--error-container);
    color: var(--error);
  }
  .version {
    font-size: 12px;
  }
  @media (max-width: 900px) {
    .tips {
      grid-template-columns: 1fr;
      gap: var(--s-2);
    }
  }
</style>
