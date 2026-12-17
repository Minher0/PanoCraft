// Typed bridge to the Rust side (src-tauri/src/lib.rs).
// Outside Tauri (plain `vite` in a browser) a small mock answers instead, so the
// interface can be designed and tested without the engine.

import { invoke as tauriInvoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export type LensType = "rectilinear" | "fisheye";
export type Projection = "auto" | "rectilinear" | "cylindrical" | "spherical" | "panini" | "mercator" | "fisheye" | "little_planet";
export type FillMode = "none" | "fast" | "ai";
export type Format = "jpeg" | "png" | "tiff";

export interface NRect { x: number; y: number; w: number; h: number }
export interface ToolStatus { name: string; found: boolean }
export interface AppStatus { version: string; tools: ToolStatus[]; engine_ready: boolean; ai_runtime: boolean; ai_model: boolean }
export interface VideoInfo { duration: number; width: number; height: number; fps: number; rotation: number; codec: string }
export interface SourceSummary { kind: "photos" | "video"; files: string[]; thumbs: string[]; video: VideoInfo | null }
export interface TimeRange { start: number | null; end: number | null }
export interface StitchSettings { lens: LensType; hfov: number | null; range: TimeRange; video_step: number; max_frames: number }
export interface PanoInfo {
  projection: number; hfov: number; vfov: number; width: number; height: number;
  is360: boolean; full_sphere: boolean; image_count: number;
  used_images: number[]; unconnected_images: number[]; approx_images: number[]; control_points: number;
}
export interface Preview {
  path: string; width: number; height: number; autocrop: NRect; bounds: NRect; coverage: number;
  /** base64 bytes, 255 = image, 0 = empty */
  mask: string; mask_width: number; mask_height: number; info: PanoInfo;
}
export interface StitchOutcome { info: PanoInfo; preview: Preview; images: number }
export interface View { projection: Projection; yaw: number; pitch: number; roll: number }
export interface FillPreview { path: string; crop: NRect; device: string }
export interface ExportOptions { path: string; format: Format; jpeg_quality: number; scale: number; crop: NRect; fill: FillMode }
export interface ExportResult { path: string; width: number; height: number; filled_pixels: number }
export interface ProgressEvent { stage: string; label: string; progress: number }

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

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!inTauri) return mock(cmd, args) as Promise<T>;
  return tauriInvoke<T>(cmd, args);
}

export const api = {
  status: () => invoke<AppStatus>("app_status"),
  openSources: (paths: string[]) => invoke<SourceSummary>("open_sources", { paths }),
  stitch: (settings: StitchSettings) => invoke<StitchOutcome>("stitch", { settings }),
  setView: (view: View) => invoke<Preview>("set_view", { view }),
  previewFill: (crop: NRect, mode: FillMode) => invoke<FillPreview>("preview_fill", { crop, mode }),
  fullSize: () => invoke<[number, number]>("full_size"),
  export: (options: ExportOptions) => invoke<ExportResult>("export", { options }),
  downloadModel: () => invoke<void>("download_model"),
  saveHuginProject: (path: string) => invoke<void>("save_hugin_project", { path }),
  cancel: () => invoke<void>("cancel"),
};

// ---------------------------------------------------------------------------
// Browser mock (development only)

let mockProgress: ((e: ProgressEvent) => void) | null = null;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function fakeJob(label: string, ms: number) {
  const steps = 12;
  for (let i = 0; i <= steps; i++) {
    mockProgress?.({ stage: "mock", label, progress: i / steps });
    await sleep(ms / steps);
  }
}

const mockInfo: PanoInfo = {
  projection: 1, hfov: 360, vfov: 57, width: 5749, height: 993, is360: true, full_sphere: false,
  image_count: 15, used_images: [...Array(15).keys()], unconnected_images: [], approx_images: [], control_points: 578,
};

const mockPreview = (): Preview => ({
  path: "/demo/preview.png", width: 2000, height: 345,
  mask: btoa(String.fromCharCode(...Array.from({ length: 40 * 7 }, (_, i) => (Math.floor(i / 40) % 6 === 0 ? 0 : 255)))), mask_width: 40, mask_height: 7,
  autocrop: { x: 0, y: 0.255, w: 1, h: 0.5 }, bounds: { x: 0, y: 0.02, w: 1, h: 0.96 }, coverage: 0.76, info: mockInfo,
});

async function mock(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "app_status":
      return { version: "dev", tools: [], engine_ready: true, ai_runtime: true, ai_model: false } satisfies AppStatus;
    case "open_sources":
      await fakeJob("Lecture de la vidéo…", 600);
      return {
        kind: "video", files: ["C:/Users/moi/Vidéos/plage.mp4"],
        thumbs: [...Array(8).keys()].map((i) => `/demo/v${i}.jpg`),
        video: { duration: 10, width: 1280, height: 720, fps: 30, rotation: 0, codec: "h264" },
      } satisfies SourceSummary;
    case "stitch":
      await fakeJob("Recherche des points communs…", 2500);
      return { info: mockInfo, preview: mockPreview(), images: 15 } satisfies StitchOutcome;
    case "set_view":
      await fakeJob("Projection des images…", 700);
      return mockPreview();
    case "preview_fill":
      await fakeJob("Complétion des bords…", 900);
      return { path: "/demo/fill.png", crop: args!.crop as NRect, device: "mock" } satisfies FillPreview;
    case "full_size":
      return [5749, 993];
    case "export":
      await fakeJob("Fusion des images…", 1500);
      return { path: (args!.options as ExportOptions).path, width: 5749, height: 981, filled_pixels: 1000 } satisfies ExportResult;
    case "download_model":
      await fakeJob("Téléchargement du modèle IA…", 1500);
      return;
    default:
      return;
  }
}
