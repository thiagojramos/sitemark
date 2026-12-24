import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, errorText, type Settings, type ThemeChoice } from "./api";

export type Tab = "search" | "batch" | "convert" | "history" | "settings";
export type ToastKind = "success" | "error" | "info" | "warn";

export interface Toast {
  id: number;
  kind: ToastKind;
  text: string;
  action?: { label: string; run: () => void };
}

export const TABS: { id: Tab; label: string; key: string }[] = [
  { id: "search", label: "Buscar", key: "1" },
  { id: "batch", label: "Lote", key: "2" },
  { id: "convert", label: "Converter arquivos", key: "3" },
  { id: "history", label: "Histórico", key: "4" },
  { id: "settings", label: "Configurações", key: "5" },
];

const THEME_ORDER: ThemeChoice[] = ["system", "dark", "light", "contrast"];
export const THEME_LABEL: Record<ThemeChoice, string> = {
  system: "Seguir o Windows",
  dark: "Escuro",
  light: "Claro",
  contrast: "Alto contraste",
};

class AppStore {
  settings = $state<Settings | null>(null);
  tab = $state<Tab>("search");
  toasts = $state<Toast[]>([]);
  historyVersion = $state(0);
  systemDark = $state(true);
  pendingSearch = $state<string | null>(null);
  pendingFiles = $state<File[] | null>(null);

  #nextToast = 1;
  #saveTimer: ReturnType<typeof setTimeout> | undefined;

  get effectiveTheme(): "dark" | "light" | "contrast" {
    const t = this.settings?.theme ?? "system";
    if (t === "system") return this.systemDark ? "dark" : "light";
    return t;
  }

  async init() {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    this.systemDark = mq.matches;
    mq.addEventListener("change", (e) => {
      this.systemDark = e.matches;
      this.applyTheme();
    });
    this.settings = await api.getSettings();
    this.applyTheme();
  }

  applyTheme() {
    const theme = this.effectiveTheme;
    document.documentElement.dataset.theme = theme;
    document.documentElement.style.fontSize = `${(15 * (this.settings?.fontScale ?? 100)) / 100}px`;
    const choice = this.settings?.theme ?? "system";
    const win = getCurrentWindow();
    win.setTheme(choice === "system" ? null : theme === "light" ? "light" : "dark").catch(() => {});
  }

  update(patch: Partial<Settings>) {
    if (!this.settings) return;
    this.settings = { ...this.settings, ...patch };
    this.applyTheme();
    clearTimeout(this.#saveTimer);
    const snapshot = $state.snapshot(this.settings) as Settings;
    this.#saveTimer = setTimeout(async () => {
      try {
        const saved = await api.saveSettings(snapshot);
        if (saved.outputDir !== snapshot.outputDir || saved.maxConnections !== snapshot.maxConnections) {
          this.settings = saved;
        }
      } catch (e) {
        this.toast("error", `Não foi possível salvar as configurações: ${errorText(e)}`);
      }
    }, 250);
  }

  cycleTheme() {
    if (!this.settings) return;
    const i = THEME_ORDER.indexOf(this.settings.theme);
    const next = THEME_ORDER[(i + 1) % THEME_ORDER.length];
    this.update({ theme: next });
    this.toast("info", `Tema: ${THEME_LABEL[next]}`, undefined, 1800);
  }

  changeFont(delta: number) {
    if (!this.settings) return;
    const v = Math.max(80, Math.min(160, this.settings.fontScale + delta));
    this.update({ fontScale: v });
  }

  toast(kind: ToastKind, text: string, action?: Toast["action"], ms = 5000) {
    const id = this.#nextToast++;
    this.toasts = [...this.toasts.slice(-3), { id, kind, text, action }];
    setTimeout(() => this.dismiss(id), ms);
  }

  dismiss(id: number) {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  searchFor(input: string) {
    this.pendingSearch = input;
    this.tab = "search";
  }

  convertFiles(files: File[]) {
    this.pendingFiles = files;
    this.tab = "convert";
  }
}

export const app = new AppStore();

export function relativeTime(ms: number): string {
  const diff = (Date.now() - ms) / 1000;
  const rtf = new Intl.RelativeTimeFormat("pt-BR", { numeric: "auto" });
  if (diff < 60) return "agora";
  if (diff < 3600) return rtf.format(-Math.round(diff / 60), "minute");
  if (diff < 86400) return rtf.format(-Math.round(diff / 3600), "hour");
  if (diff < 86400 * 30) return rtf.format(-Math.round(diff / 86400), "day");
  return new Date(ms).toLocaleDateString("pt-BR");
}
