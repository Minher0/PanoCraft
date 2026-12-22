<script lang="ts">
  // The panoramas kept on the phone, as wide as the screen: that is their shape.
  import { fileUrl, phoneApi, type AppStatus, type SavedProject } from "./api";
  import Icon from "./Icon.svelte";
  import Sheet from "./Sheet.svelte";
  import UpdateCard from "./UpdateCard.svelte";
  import Version from "./Version.svelte";

  let { projects, status, picking, onopen, onnew, onchange }: { projects: SavedProject[] | null; status: AppStatus | null; picking: boolean; onopen: (p: SavedProject) => void; onnew: () => void; onchange: () => void } = $props();

  let chosen = $state.raw<SavedProject | null>(null);
  let sure = $state(false);

  const day = new Intl.DateTimeFormat("fr", { day: "numeric", month: "long" });
  const year = new Intl.DateTimeFormat("fr", { day: "numeric", month: "long", year: "numeric" });
  const when = (t: number) => (new Date(t).getFullYear() === new Date().getFullYear() ? day : year).format(t);
  const missing = $derived(status ? status.tools.filter((t) => !t.found).map((t) => t.name) : []);

  async function remove() {
    const p = chosen!;
    chosen = null;
    await phoneApi.deleteProject(p.path);
    onchange();
  }
</script>

<section class="library">
  <h1>Panoramas</h1>
  {#if missing.length}
    <p class="broken" role="alert">Moteur incomplet : {missing.join(", ")}. Réinstallez PanoCraft.</p>
  {/if}
  <div class="news"><UpdateCard /></div>
  {#if projects?.length}
    <ul>
      {#each projects as p (p.path)}
        <li>
          <button class="open" onclick={() => onopen(p)} aria-label="Ouvrir {p.name}">
            {#if p.thumb}<img src={fileUrl(p.thumb)} alt="" />{:else}<span class="blank"></span>{/if}
          </button>
          <div class="about">
            <button class="name" onclick={() => onopen(p)} tabindex="-1" aria-hidden="true"><strong>{p.name}</strong><span class="quiet num">{when(p.modified)} · {Math.max(1, Math.round(p.size / 1e6))} Mo</span></button>
            <button class="btn icon plain" onclick={() => { sure = false; chosen = p; }} aria-label="Actions pour {p.name}" aria-haspopup="dialog"><Icon name="more" size={22} /></button>
          </div>
        </li>
      {/each}
    </ul>
  {:else if projects}
    <div class="none">
      <h2>Aucun panorama</h2>
      <p class="quiet">Tournez sur vous-même en prenant des photos, ou en filmant lentement. PanoCraft assemble le tout, jusqu'à la sphère 360°.</p>
    </div>
  {/if}
  <p class="which-one quiet"><Version {status} /></p>
</section>

<div class="foot"><button class="btn primary large new" onclick={onnew} disabled={picking}>{#if picking}Lecture des fichiers…{:else}<Icon name="plus" size={20} />Nouveau panorama{/if}</button></div>

{#if chosen}
  {@const p = chosen}
  <Sheet label={p.name} onclose={() => (chosen = null)}>
    <h2 class="which">{sure ? `Supprimer « ${p.name} » ?` : p.name}</h2>
    {#if sure}
      <p class="quiet said">Le projet sera effacé du téléphone. Vos photos, vos vidéos et les images déjà exportées restent en place.</p>
      <div class="acts">
        <button class="btn large" onclick={() => (sure = false)}>Annuler</button>
        <button class="btn large danger" onclick={remove}>Supprimer</button>
      </div>
    {:else}
      <div class="acts">
        <button class="btn large" onclick={() => { chosen = null; phoneApi.show(p.path, true); }}><Icon name="share" size={20} />Partager</button>
        <button class="btn large danger" onclick={() => (sure = true)}><Icon name="trash" size={20} />Supprimer</button>
      </div>
    {/if}
  </Sheet>
{/if}

<style>
  .library {
    height: 100%;
    overflow: auto;
    padding: calc(var(--safe-top) + 20px) max(16px, var(--safe-right)) calc(var(--safe-bottom) + 110px) max(16px, var(--safe-left));
    background: var(--stage);
    animation: page var(--motion-default-effects) backwards;
  }
  h1 {
    margin-bottom: 14px;
    font-size: 32px;
    letter-spacing: -0.01em;
  }
  ul {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(320px, 100%), 1fr));
    gap: 22px 16px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .open {
    display: block;
    width: 100%;
    padding: 0;
    border: 0;
    border-radius: 14px;
    background: var(--well);
    overflow: hidden;
    transition: transform var(--motion-fast-spatial);
  }
  .open:active {
    transform: scale(0.98);
  }
  img,
  .blank {
    display: block;
    width: 100%;
    aspect-ratio: 2.4;
    object-fit: cover;
  }
  .about {
    display: flex;
    align-items: center;
    padding-left: 4px;
  }
  .name {
    display: grid;
    flex: 1;
    min-width: 0;
    padding: 6px 0;
    border: 0;
    background: none;
    text-align: left;
  }
  .name strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 16px;
    font-weight: 600;
  }
  .name span {
    font-size: 13px;
  }
  .none {
    display: grid;
    align-content: center;
    gap: var(--s-2);
    min-height: 60vh;
    text-align: center;
  }
  .none h2 {
    font-size: 20px;
  }
  .none p {
    max-width: 340px;
    margin: 0 auto;
    text-wrap: pretty;
  }
  .news :global(.update) {
    margin-bottom: 22px;
  }
  .which-one {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 0 6px;
    margin-top: 28px;
    font-size: 13px;
  }
  .broken {
    margin-bottom: var(--s-4);
    padding: var(--s-3) var(--s-4);
    border-radius: var(--r-control);
    background: var(--danger-fill);
    color: var(--danger);
  }
  .foot {
    position: fixed;
    inset: auto 0 0;
    display: grid;
    padding: 28px max(16px, var(--safe-right)) calc(var(--safe-bottom) + 16px) max(16px, var(--safe-left));
    /* the list fades out under the button */
    background: linear-gradient(to top, var(--stage) 55%, transparent);
    pointer-events: none;
  }
  .new {
    justify-self: center;
    width: min(420px, 100%);
    box-shadow: var(--float);
    pointer-events: auto;
  }
  .which {
    font-size: 19px;
    overflow-wrap: anywhere;
  }
  .said {
    margin-top: var(--s-2);
  }
  .acts {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--s-2);
    margin-top: var(--s-4);
  }
</style>
