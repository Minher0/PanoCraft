<script lang="ts">
  import { inTauri, type AppStatus } from "./api";
  import UpdateCard from "./UpdateCard.svelte";
  import Version from "./Version.svelte";

  let { status, onOpen, onOpenProject }: { status: AppStatus | null; onOpen: (paths: string[]) => void; onOpenProject: () => void } = $props();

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
  <div class="ask">
    <h1>Glissez ici vos photos ou une vidéo</h1>
    <p class="quiet">Un dossier convient aussi. JPEG, PNG, TIFF, MP4, MOV…</p>
    <div class="acts">
      <button class="btn primary large drop" onclick={choose}>Choisir des fichiers…</button>
      <button class="btn large" onclick={onOpenProject}>Ouvrir un projet…</button>
    </div>
    {#if missing.length}
      <p class="broken" role="alert">
        Moteur incomplet : {missing.join(", ")} introuvable{missing.length > 1 ? "s" : ""}. Un antivirus l'a peut-être mis en quarantaine :
        autorisez-le dans Sécurité Windows › Protection contre les virus › Historique de protection, puis réinstallez PanoCraft.
      </p>
    {/if}
  </div>

  <footer>
    <div class="news"><UpdateCard /></div>
    <dl>
      <div>
        <dt>Avec des photos</dt>
        <dd>Tournez sur vous-même et gardez environ un tiers de l'image précédente à chaque prise.</dd>
      </div>
      <div>
        <dt>Avec une vidéo</dt>
        <dd>Balayez lentement la scène. PanoCraft choisit les meilleures images.</dd>
      </div>
      <div>
        <dt>Pour une sphère 360°</dt>
        <dd>Faites plusieurs rangées : l'horizon, puis le haut, puis le bas.</dd>
      </div>
    </dl>
    <p class="sign quiet">
      <svg viewBox="20 22 216 208" aria-hidden="true"><path d="M40 72 H62.67 A16 16 0 0 1 78.67 88 V110 A16 16 0 0 1 62.67 126 H40 A16 16 0 0 1 24 110 V88 A16 16 0 0 1 40 72 Z M40 154 H62.67 A16 16 0 0 1 78.67 170 V182 A16 16 0 0 1 62.67 198 H40 A16 16 0 0 1 24 182 V170 A16 16 0 0 1 40 154 Z M116.67 26 H139.33 A16 16 0 0 1 155.33 42 V110 A16 16 0 0 1 139.33 126 H116.67 A16 16 0 0 1 100.67 110 V42 A16 16 0 0 1 116.67 26 Z M116.67 154 H139.33 A16 16 0 0 1 155.33 170 V210 A16 16 0 0 1 139.33 226 H116.67 A16 16 0 0 1 100.67 210 V170 A16 16 0 0 1 116.67 154 Z M193.33 52 H216 A16 16 0 0 1 232 68 V110 A16 16 0 0 1 216 126 H193.33 A16 16 0 0 1 177.33 110 V68 A16 16 0 0 1 193.33 52 Z M193.33 154 H216 A16 16 0 0 1 232 170 V170 A16 16 0 0 1 216 186 H193.33 A16 16 0 0 1 177.33 170 V170 A16 16 0 0 1 193.33 154 Z" /></svg>
      <Version {status} />
    </p>
  </footer>
</section>

<style>
  .home {
    display: grid;
    grid-template-rows: 1fr auto;
    height: 100%;
    padding: var(--bar) var(--s-6) var(--s-5);
    overflow: auto;
    background: var(--stage);
    animation: page var(--motion-default-effects) backwards;
  }
  .ask {
    display: grid;
    align-content: center;
    justify-items: center;
    gap: var(--s-2);
    text-align: center;
  }
  h1 {
    font-size: 32px;
    line-height: 1.2;
    font-weight: 700;
    letter-spacing: -0.01em;
  }
  .ask .quiet {
    font-size: 15px;
  }
  .acts {
    display: flex;
    gap: var(--s-2);
    margin-top: var(--s-5);
  }
  .broken {
    max-width: 640px;
    margin-top: var(--s-5);
    padding: var(--s-3) var(--s-4);
    border-radius: var(--r-control);
    background: var(--danger-fill);
    color: var(--danger);
    text-align: left;
    user-select: text;
  }
  footer {
    display: grid;
    gap: var(--s-5);
    width: min(960px, 100%);
    margin: 0 auto;
  }
  .news {
    justify-self: center;
    width: min(520px, 100%);
  }
  .news:empty {
    display: none;
  }
  dl {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--s-6);
    margin: 0;
  }
  dt {
    margin-bottom: 2px;
    font-weight: 600;
  }
  dd {
    margin: 0;
    color: var(--text-2);
    text-wrap: pretty;
  }
  .sign {
    display: flex;
    align-items: center;
    gap: var(--s-2);
    padding-top: var(--s-4);
    border-top: 1px solid var(--line);
    font-size: 12px;
  }
  .sign svg {
    width: 16px;
    height: 16px;
    fill: var(--brand);
  }
</style>
