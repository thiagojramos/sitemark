import { Channel, invoke } from "@tauri-apps/api/core";

export type ConflictPolicy = "backupReplace" | "ask" | "suffix";
export type ThemeChoice = "system" | "dark" | "light" | "contrast";

export interface Adjust {
  trim: boolean;
  background: string | null;
  radius: number;
  padding: number;
}

export interface Settings {
  outputDir: string;
  autoSave: boolean;
  conflictPolicy: ConflictPolicy;
  useServices: boolean;
  maxConnections: number;
  batchParallel: number;
  theme: ThemeChoice;
  fontScale: number;
  adjust: Adjust;
}

export interface CandidateInfo {
  id: number;
  url: string;
  origin: string;
  format: string;
  width: number;
  height: number;
  frames: number[];
  score: number;
  thumb: string;
  replaces: number | null;
}

export interface Attempt {
  url: string;
  origin: string;
  ok: boolean;
  detail: string;
  ms: number;
}

export type FetchEvent =
  | { type: "site"; siteName: string; host: string; apex: string }
  | { type: "progress"; done: number; total: number; message: string }
  | { type: "candidate"; candidate: CandidateInfo }
  | { type: "removed"; id: number }
  | { type: "attempt"; attempt: Attempt };

export interface FetchSummary {
  siteName: string;
  host: string;
  apex: string;
  candidates: CandidateInfo[];
  cancelled: boolean;
  elapsedMs: number;
}

export interface SiteSuggestion {
  title: string;
  domain: string;
  url: string;
  siteName: string;
  exact: boolean;
}

export type SaveOutcome =
  | { status: "saved"; path: string; fileName: string; replaced: boolean; backup: string | null }
  | { status: "conflict"; existing: string; fileName: string }
  | { status: "skipped"; existing: string; fileName: string };

export interface Preview {
  large: string;
  sizes: { size: number; url: string }[];
}

export type BatchStatus = "searching" | "fetching" | "saved" | "skipped" | "failed" | "needsChoice" | "cancelled";

export interface BatchEvent {
  index: number;
  status: BatchStatus;
  message: string;
  fileName: string | null;
  path: string | null;
  thumb: string | null;
  suggestions: SiteSuggestion[];
}

export interface BatchItem {
  index: number;
  input: string;
  url: string | null;
}

export interface ConvertResult {
  name: string;
  outcome: SaveOutcome | null;
  error: string | null;
  thumb: string | null;
  format: string | null;
  size: string | null;
}

export interface FolderReport {
  converted: number;
  normalized: number;
  alreadyOk: number;
  moved: number;
  errors: [string, string][];
  log: string[];
}

export interface HistoryEntry {
  id: number;
  fileName: string;
  path: string;
  site: string;
  sourceUrl: string;
  format: string;
  savedAt: number;
  thumb: string;
}

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  cancelJob: (jobId: string) => invoke<void>("cancel_job", { jobId }),
  suggestedStem: (input: string) => invoke<string>("suggested_stem", { input }),
  isUrl: (input: string) => invoke<boolean>("is_url", { input }),
  existingFile: (stem: string) => invoke<string | null>("existing_file", { stem }),
  searchSites: (jobId: string, query: string) => invoke<SiteSuggestion[]>("search_sites", { jobId, query }),
  sitePreview: (host: string) => invoke<string | null>("site_preview", { host }),
  fetchIcons(jobId: string, url: string, onEvent: (e: FetchEvent) => void) {
    const channel = new Channel<FetchEvent>();
    channel.onmessage = onEvent;
    return invoke<FetchSummary>("fetch_icons", { jobId, url, onEvent: channel });
  },
  preview: (candidateId: number, adjust: Adjust) => invoke<Preview>("preview", { candidateId, adjust }),
  saveIcon: (args: { candidateId: number; stem: string; adjust: Adjust; policy: ConflictPolicy | null; auto: boolean; site: string }) =>
    invoke<SaveOutcome>("save_icon", args),
  batchStart(jobId: string, items: BatchItem[], onEvent: (e: BatchEvent) => void) {
    const channel = new Channel<BatchEvent>();
    channel.onmessage = onEvent;
    return invoke<void>("batch_start", { jobId, items, onEvent: channel });
  },
  convertFile: (name: string, bytes: Uint8Array, policy: ConflictPolicy | null) =>
    invoke<ConvertResult>("convert_file", bytes, {
      headers: { "x-name": encodeURIComponent(name), ...(policy ? { "x-policy": policy } : {}) },
    }),
  convertPaths: (paths: string[], policy: ConflictPolicy | null) => invoke<ConvertResult[]>("convert_paths", { paths, policy }),
  processFolder: (dir: string) => invoke<FolderReport>("process_folder", { dir }),
  historyList: () => invoke<HistoryEntry[]>("history_list"),
  historyRemove: (id: number | null) => invoke<HistoryEntry[]>("history_remove", { id }),
  pathExists: (path: string) => invoke<boolean>("path_exists", { path }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  openDir: (path: string) => invoke<void>("open_dir", { path }),
  writeText: (path: string, contents: string) => invoke<void>("write_text", { path, contents }),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
