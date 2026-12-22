// Typed bridge to the Rust side (src-tauri/src/lib.rs).
// Outside Tauri (plain `vite` in a browser) a small mock answers instead, so the
// interface can be designed and tested without the engine.

import { invoke as tauriInvoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Edit, SourceChoices } from "./doc.svelte";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export type LensType = "rectilinear" | "fisheye";
export type Projection = "auto" | "rectilinear" | "cylindrical" | "spherical" | "panini" | "mercator" | "fisheye" | "little_planet";
export type FillMode = "none" | "fast";
export type Format = "jpeg" | "png" | "tiff";

export interface NRect { x: number; y: number; w: number; h: number }
export interface ToolStatus { name: string; found: boolean }
export interface AppStatus { version: string; tools: ToolStatus[]; engine_ready: boolean; /** newer versions can be looked for from here */ updates: boolean }
export interface VideoInfo { duration: number; width: number; height: number; fps: number; rotation: number; codec: string }
export interface SourceSummary { kind: "photos" | "video"; files: string[]; thumbs: string[]; video: VideoInfo | null; missing: boolean }
export interface TimeRange { start: number | null; end: number | null }
export interface StitchSettings { lens: LensType; hfov: number | null; range: TimeRange; video_step: number; max_frames: number }
export interface PanoInfo {
  projection: number; hfov: number; vfov: number; width: number; height: number;
  is360: boolean; full_sphere: boolean; image_count: number;
  used_images: number[]; unconnected_images: number[]; approx_images: number[]; control_points: number;
}
export interface Preview {
  path: string; width: number; height: number; autocrop: NRect; autocrop_filled: NRect; bounds: NRect; coverage: number;
  /** base64 bytes, 255 = image, 0 = empty */
  mask: string; mask_width: number; mask_height: number; info: PanoInfo;
}
export interface StitchOutcome { info: PanoInfo; preview: Preview; images: number; view: View }
export interface OpenedProject { summary: SourceSummary; outcome: StitchOutcome | null; ui: { choices?: SourceChoices; edit?: Edit | null } | null }
export interface View { projection: Projection; yaw: number; pitch: number; roll: number }
export interface FillPreview { path: string; crop: NRect }
export interface ExportOptions { path: string; format: Format; jpeg_quality: number; scale: number; crop: NRect; fill: FillMode }
export interface ExportResult { path: string; width: number; height: number; filled_pixels: number }
export interface SavedProject { path: string; name: string; modified: number; size: number; thumb: string | null }
/** A newer version; `notes` in Markdown. */
export interface Update { version: string; notes: string; size: number }
export interface ProgressEvent { doc: number; stage: string; label: string; detail: string; progress: number; next: number; share: number }

/** URL usable in <img>/<video> for a local file. */
export const fileUrl = (path: string): string => (inTauri ? convertFileSrc(path) : path);

export const isCancelled = (e: unknown): boolean => String(e) === "cancelled";

export function onProgress(cb: (e: ProgressEvent) => void): Promise<() => void> {
  if (!inTauri) {
    mockProgress = cb;
    return Promise.resolve(() => (mockProgress = null));
  }
  return listen<ProgressEvent>("progress", (e) => cb(e.payload));
}

export function onUpdateProgress(cb: (share: number) => void): Promise<() => void> {
  if (!inTauri) {
    mockUpdate = cb;
    return Promise.resolve(() => (mockUpdate = null));
  }
  return listen<number>("update-progress", (e) => cb(e.payload));
}

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!inTauri) return mock(cmd, args) as Promise<T>;
  return tauriInvoke<T>(cmd, args);
}

/** Files to open, sent when PanoCraft is started again on a project. */
export function onOpenFiles(cb: (paths: string[]) => void): Promise<() => void> {
  return inTauri ? listen<string[]>("open-files", (e) => cb(e.payload)) : Promise.resolve(() => {});
}

/** Asks where to save a file; null if the user gives up. */
export async function pickSave(title: string, name: string, kind: string, ext: string): Promise<string | null> {
  const test = (window as unknown as { __PANOCRAFT_TEST_SAVE__?: Record<string, string> }).__PANOCRAFT_TEST_SAVE__?.[ext];
  if (test) return test;
  if (!inTauri) return name;
  const { save } = await import("@tauri-apps/plugin-dialog");
  return save({ title, defaultPath: name, filters: [{ name: kind, extensions: [ext] }] });
}

export const api = {
  status: () => invoke<AppStatus>("app_status"),
  givenFiles: () => invoke<string[]>("given_files"),
  openSources: (doc: number, paths: string[]) => invoke<SourceSummary>("open_sources", { doc, paths }),
  stitch: (doc: number, settings: StitchSettings) => invoke<StitchOutcome>("stitch", { doc, settings }),
  setView: (doc: number, view: View) => invoke<Preview>("set_view", { doc, view }),
  previewFill: (doc: number, crop: NRect) => invoke<FillPreview>("preview_fill", { doc, crop }),
  fullSize: (doc: number) => invoke<[number, number]>("full_size", { doc }),
  export: (doc: number, options: ExportOptions) => invoke<ExportResult>("export", { doc, options }),
  saveProject: (doc: number, path: string, ui: unknown) => invoke<string>("save_project", { doc, path, ui }),
  openProject: (doc: number, path: string) => invoke<OpenedProject>("open_project", { doc, path }),
  closeDoc: (doc: number) => invoke<void>("close_doc", { doc }),
  saveHuginProject: (doc: number, path: string) => invoke<void>("save_hugin_project", { doc, path }),
  cancel: (doc: number) => invoke<void>("cancel", { doc }),
  checkUpdate: () => invoke<Update | null>("check_update"),
  downloadUpdate: () => invoke<void>("download_update"),
  installUpdate: () => invoke<void>("install_update"),
};

/** Only on a phone (src-tauri/src/android.rs). */
export const phoneApi = {
  pick: (kind: "photos" | "video" | "project") => invoke<string[]>("pick_files", { kind }),
  exportPath: (name: string) => invoke<string>("export_path", { name }),
  publish: (path: string) => invoke<{ uri: string }>("publish", { path }),
  show: (target: string, share: boolean) => invoke<void>("show_file", { target, share }),
  projects: () => invoke<SavedProject[]>("list_projects"),
  projectPath: (name: string) => invoke<string>("project_path", { name }),
  deleteProject: (path: string) => invoke<void>("delete_project", { path }),
  leave: () => invoke<void>("leave"),
};

// ---------------------------------------------------------------------------
// Browser mock (development only)

let mockProgress: ((e: ProgressEvent) => void) | null = null;
let mockUpdate: ((share: number) => void) | null = null;
const cancelled = new Set<number>();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Goes through `stages`: [stage, label, what is counted]. */
async function fakeJob(doc: number, stages: [string, string, string][], ms: number) {
  const steps = 14;
  cancelled.delete(doc);
  for (const [k, [stage, label, what]] of stages.entries()) {
    for (let i = 0; i <= steps; i++) {
      const at = (n: number) => (k + n / steps) / stages.length;
      mockProgress?.({ doc, stage, label, detail: `${i} / ${steps} ${what}`, progress: at(i), next: at(Math.min(steps, i + 1)), share: i / steps });
      await sleep(ms / steps / stages.length);
      if (cancelled.has(doc)) throw "cancelled";
    }
  }
}

const mockInfo: PanoInfo = {
  projection: 1, hfov: 360, vfov: 57, width: 5749, height: 993, is360: true, full_sphere: false,
  image_count: 15, used_images: [...Array(15).keys()], unconnected_images: [], approx_images: [], control_points: 578,
};

let shots = 0;
const mockPreview = (): Preview => ({
  path: `/demo/preview.png?${++shots}`, width: 2000, height: 345,
  mask: btoa(String.fromCharCode(...Array.from({ length: 40 * 7 }, (_, i) => (Math.floor(i / 40) % 6 === 0 ? 0 : 255)))), mask_width: 40, mask_height: 7,
  autocrop: { x: 0, y: 0.255, w: 1, h: 0.5 }, autocrop_filled: { x: 0, y: 0.2, w: 1, h: 0.6 }, bounds: { x: 0, y: 0.02, w: 1, h: 0.96 }, coverage: 0.76, info: mockInfo,
});
const mockSources = (missing = false): SourceSummary => ({
  kind: "video", files: ["C:/Users/moi/Vidéos/plage.mp4"],
  thumbs: [...Array(8).keys()].map((i) => `/demo/v${i}.jpg`),
  video: { duration: 10, width: 1280, height: 720, fps: 30, rotation: 0, codec: "h264" }, missing,
});
const mockPhotos = (): SourceSummary => ({
  kind: "photos", files: [...Array(24).keys()].map((i) => `C:/Users/moi/Images/DSC_${100 + i}.jpg`),
  thumbs: [...Array(24).keys()].map((i) => `/demo/v${i % 8}.jpg`), video: null, missing: false,
});
const mockOutcome = (): StitchOutcome => ({ info: mockInfo, preview: mockPreview(), images: 15, view: { projection: "auto", yaw: 0, pitch: 0, roll: 0 } });

async function mock(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
  const doc = (args?.doc as number) ?? 0;
  const slow = Number(new URLSearchParams(location.search).get("slow") ?? 1);
  switch (cmd) {
    case "app_status":
      return { version: "dev", tools: [], engine_ready: true, updates: true } satisfies AppStatus;
    case "given_files":
      return [];
    case "open_sources":
      await fakeJob(doc, [["open", "Lecture de la vidéo…", "vignettes"]], 600);
      return new URLSearchParams(location.search).has("photos") ? mockPhotos() : mockSources();
    case "open_project":
      await fakeJob(doc, [["open", "Ouverture du projet…", "Mo"]], 600);
      return { summary: mockSources(true), outcome: mockOutcome(), ui: null } satisfies OpenedProject;
    case "save_project":
      await fakeJob(doc, [["save", "Enregistrement du projet…", "Mo"]], 600);
      return args!.path;
    case "stitch":
      await fakeJob(doc, [["read", "Lecture de la vidéo…", "images"], ["track", "Suivi du mouvement de la caméra…", "images"], ["extract", "Extraction des images…", "images"], ["match", "Recherche des repères…", "images"], ["align", "Alignement des images…", "passes"], ["preview", "Fusion des images…", "images"]], 3000 * slow);
      return mockOutcome();
    case "set_view":
      await fakeJob(doc, [["preview", "Calcul de l'aperçu…", "images"]], 350 * slow);
      return mockPreview();
    case "preview_fill":
      await fakeJob(doc, [["fill", "Remplissage des zones vides…", "zones"]], 200);
      return { path: "/demo/fill.png", crop: args!.crop as NRect } satisfies FillPreview;
    case "full_size":
      return [5749, 993];
    case "export":
      await fakeJob(doc, [["project", "Projection des images…", "images"], ["blend", "Fusion des images…", "images"], ["save", "Enregistrement du fichier…", "Mo"]], 2000 * slow);
      return { path: (args!.options as ExportOptions).path, width: 5749, height: 981, filled_pixels: 1000 } satisfies ExportResult;
    case "cancel":
      cancelled.add(doc);
      return;
    case "check_update":
      await sleep(400);
      return new URLSearchParams(location.search).has("maj")
        ? ({ version: "0.5.0", size: 52.4e6, notes: "PanoCraft arrive sur Android.\n\n### Nouveautés\n\n- **Mise à jour depuis l'application**, sur Windows et sur Android.\n- **Photos HEIC** sur Android.\n\n### Retiré\n\n- **Le remplissage par IA.**" } satisfies Update)
        : null;
    case "download_update":
      for (let i = 0; i <= 40; i++) {
        mockUpdate?.(i / 40);
        await sleep(50 * slow);
      }
      return;
    case "pick_files":
      return ["C:/Users/moi/Vidéos/plage.mp4"];
    case "export_path":
      return args!.name;
    case "publish":
      return { uri: "content://demo" };
    case "project_path":
      return `/projets/${args!.name}.panocraft`;
    case "list_projects":
      return new URLSearchParams(location.search).has("vide")
        ? []
        : ["Plage du soir", "Balcon", "Col enneigé"].map((name, i) => ({ path: `/projets/${name}.panocraft`, name, modified: Date.now() - i * 86400000 * 3, size: (i + 1) * 41e6, thumb: "/demo/preview.png" })) satisfies SavedProject[];
    default:
      return;
  }
}
