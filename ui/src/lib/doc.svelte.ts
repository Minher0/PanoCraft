// A document: one tab, one panorama, with everything the screens show about it.

import { api, isCancelled, type ExportResult, type FillMode, type FillPreview, type Format, type LensType, type NRect, type OpenedProject, type Preview, type ProgressEvent, type SourceSummary, type StitchOutcome, type StitchSettings, type View } from "./api";

export type Screen = "home" | "sources" | "editor";
export type CropPreset = "auto" | "filled" | "bounds" | "custom";

/** Choices of the import screen. */
export interface SourceChoices { preset: string; start: number; end: number; dense: boolean }

/** Choices of the editor. */
export interface Edit {
  view: View;
  tab: "projection" | "crop";
  crop: NRect;
  cropPreset: CropPreset;
  fillOn: boolean;
  fillMode: FillMode;
  format: Format;
  quality: number;
  scale: number;
}

/** Lenses offered, by kind of source. */
export interface Lens { id: string; label: string; lens: LensType; hfov: number | null; hint: string }
const WIDE: Lens = { id: "wide", label: "Ultra grand-angle", lens: "rectilinear", hfov: 100, hint: "Pour l'objectif 0,5× des smartphones." };
export const LENSES: Record<SourceSummary["kind"], Lens[]> = {
  photos: [
    { id: "auto", label: "Automatique", lens: "rectilinear", hfov: null, hint: "D'après les informations que l'appareil a écrites dans les photos." },
    WIDE,
    { id: "fisheye", label: "Fisheye", lens: "fisheye", hfov: null, hint: "Pour un objectif fisheye ou une caméra d'action." },
  ],
  video: [
    { id: "auto", label: "Automatique", lens: "rectilinear", hfov: null, hint: "Champ de vision mesuré dans la vidéo : smartphone, drone…" },
    WIDE,
    { id: "action", label: "Caméra d'action", lens: "fisheye", hfov: 120, hint: "Pour une GoPro ou une Insta360 en mode large." },
  ],
};

export interface Step { id: string; name: string; state: "todo" | "now" | "done"; ms: number }

export interface Busy {
  label: string;
  detail: string;
  progress: number;
  next: number;
  share: number;
  modal: boolean;
  cancellable: boolean;
  steps: Step[];
  /** performance.now() of the start, of the last news, of the count under way */
  started: number;
  heard: number;
  counting: number;
  /** usual time between two pieces of news, ms */
  pace: number;
  stage: string;
}

const PLANS = {
  video: [["read", "Lecture de la vidéo"], ["track", "Mouvement de la caméra"], ["extract", "Extraction des meilleures images"], ["match", "Points communs entre les images"], ["align", "Alignement et couleurs"], ["preview", "Aperçu"]],
  photos: [["prepare", "Préparation des photos"], ["match", "Points communs entre les photos"], ["align", "Alignement et couleurs"], ["preview", "Aperçu"]],
  export: [["project", "Projection des images en pleine résolution"], ["blend", "Fusion des images"], ["save", "Écriture du fichier"]],
  exportFill: [["project", "Projection des images en pleine résolution"], ["blend", "Fusion des images"], ["fill", "Remplissage des zones vides"], ["save", "Écriture du fichier"]],
} satisfies Record<string, [string, string][]>;
export type Plan = keyof typeof PLANS;

export interface RunOptions { modal?: boolean; cancellable?: boolean; plan?: Plan }

export const fileName = (p: string) => p.split(/[\\/]/).pop() ?? p;
/** 83.4 -> "1:23,4" */
export const clock = (t: number) => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, "0")}`.replace(".", ",");
const stem = (p: string) => fileName(p).replace(/\.[^.]+$/, "");

let lastId = 0;

export class Doc {
  readonly id = ++lastId;
  screen = $state<Screen>("home");
  sources = $state<SourceSummary | null>(null);
  choices = $state<SourceChoices>({ preset: "", start: 0, end: 0, dense: false });
  outcome = $state.raw<StitchOutcome | null>(null);
  preview = $state.raw<Preview | null>(null);
  edit = $state<Edit | null>(null);
  fillPreview = $state.raw<FillPreview | null>(null);
  /** (`uri`: in the gallery of a phone) */
  lastExport = $state.raw<(ExportResult & { uri?: string }) | null>(null);
  /** Project file, once saved. */
  path = $state<string | null>(null);
  /** Something would be lost by closing. */
  dirty = $state(false);
  busy = $state<Busy | null>(null);
  error = $state<string | null>(null);
  /** The export options are open. */
  exporting = $state(false);
  private idle: Promise<unknown> = Promise.resolve();

  baseName = $derived(this.path ? stem(this.path) : this.sources?.files.length ? stem(this.sources.files[0]) : "panorama");
  lens = $derived.by(() => {
    const all = LENSES[this.sources?.kind ?? "photos"];
    return all.find((l) => l.id === this.choices.preset) ?? all[0];
  });
  title = $derived(this.path ? stem(this.path) : !this.sources ? "Nouveau" : this.sources.kind === "photos" && this.sources.files.length > 1 ? `${this.baseName} (${this.sources.files.length} photos)` : this.baseName);

  /** Runs a job of the engine, showing its progress in this tab. Modal jobs cover the tab. */
  async run<T>(label: string, f: () => Promise<T>, opts: RunOptions = {}): Promise<T | undefined> {
    const now = performance.now();
    this.busy = {
      label, detail: "", progress: 0, next: 0, share: 0, stage: "",
      modal: opts.modal ?? true, cancellable: opts.cancellable ?? true,
      steps: opts.plan ? PLANS[opts.plan].map(([id, name]) => ({ id, name, state: "todo", ms: 0 })) : [],
      started: now, heard: now, counting: now, pace: 3000,
    };
    this.error = null;
    const job = f();
    this.idle = job.catch(() => {});
    try {
      return await job;
    } catch (e) {
      if (!isCancelled(e)) this.error = String(e);
      return undefined;
    } finally {
      this.busy = null;
    }
  }

  hear(e: ProgressEvent) {
    const b = this.busy;
    if (!b) return;
    const now = performance.now();
    if (e.label !== b.label || e.share < b.share) b.counting = now;
    if (e.progress > b.progress) b.pace = Math.min(20000, Math.max(400, 0.5 * b.pace + 0.5 * (now - b.heard)));
    const at = b.steps.findIndex((s) => s.id === e.stage);
    if (at >= 0) {
      b.steps.forEach((s, i) => {
        if (s.state === "now") s.ms += now - b.heard;
        s.state = i < at ? "done" : i === at ? "now" : "todo";
      });
    }
    Object.assign(b, { label: e.label, detail: e.detail, share: e.share, stage: e.stage, progress: Math.max(b.progress, e.progress), next: Math.max(b.progress, e.next), heard: now });
  }

  /** Interrupts the job under way and waits for its end. */
  async stop() {
    if (this.busy) {
      await api.cancel(this.id);
      await this.idle;
    }
  }

  async openSources(paths: string[]): Promise<boolean> {
    const s = await this.run("Lecture des fichiers…", () => api.openSources(this.id, paths), { cancellable: false });
    if (!s) return false;
    this.sources = s;
    this.choices = { preset: "", start: 0, end: s.video?.duration ?? 0, dense: false };
    this.outcome = this.preview = this.edit = this.fillPreview = this.lastExport = this.path = null;
    this.dirty = true;
    this.screen = "sources";
    return true;
  }

  async stitch() {
    if (!this.sources) return;
    const { start, end, dense } = this.choices;
    const length = this.sources.video?.duration ?? 0;
    const settings: StitchSettings = {
      lens: this.lens.lens,
      hfov: this.lens.hfov,
      range: { start: start > 0.05 ? start : null, end: length && end < length - 0.05 ? end : null },
      video_step: dense ? 0.3 : 0.4,
      max_frames: dense ? 110 : 80,
    };
    const o = await this.run("Préparation…", () => api.stitch(this.id, settings), { plan: this.sources?.kind === "video" ? "video" : "photos" });
    if (!o) return;
    this.show(o);
    this.dirty = true;
  }

  private show(o: StitchOutcome, saved?: Partial<Edit>) {
    this.outcome = o;
    this.preview = o.preview;
    this.fillPreview = this.lastExport = null;
    // export settings carry over when the same images are assembled again
    const { format = "jpeg", quality = 92, scale = 1, fillMode = "ai" } = saved ?? this.edit ?? {};
    this.edit = { tab: "projection", crop: o.preview.autocrop, cropPreset: "auto", fillOn: false, ...saved, view: o.view, format, quality, scale, fillMode };
    // projects made before 0.4 may have been saved on the former export screen
    if ((this.edit.tab as string) === "export") this.edit.tab = "crop";
    this.exporting = false;
    this.screen = "editor";
  }

  async openProject(path: string): Promise<boolean> {
    const o: OpenedProject | undefined = await this.run("Ouverture du projet…", () => api.openProject(this.id, path));
    if (!o) return false;
    this.sources = o.summary;
    this.choices = o.ui?.choices ?? { preset: "", start: 0, end: o.summary.video?.duration ?? 0, dense: false };
    this.path = path;
    this.dirty = false;
    if (o.outcome) this.show(o.outcome, o.ui?.edit ?? undefined);
    else this.screen = "sources";
    return true;
  }

  /** False when it failed (the reason is then in `error`). */
  async save(path: string, quiet = false): Promise<boolean> {
    const ui = { choices: $state.snapshot(this.choices), edit: $state.snapshot(this.edit) };
    const p = await this.run("Enregistrement du projet…", () => api.saveProject(this.id, path, ui), { modal: !quiet });
    if (!p) return false;
    this.path = p;
    this.dirty = false;
    return true;
  }
}
