import { create } from "zustand";
import {
  api,
  type Account,
  type Overview,
  type RequestLog,
} from "../lib/api";

export type Page = "overview" | "accounts" | "logs" | "settings";

interface AppState {
  page: Page;
  setPage: (p: Page) => void;

  overview: Overview | null;
  accounts: Account[];
  logs: RequestLog[];
  settings: Record<string, unknown>;

  loading: boolean;
  error: string | null;
  toast: string | null;

  refresh: () => Promise<void>;
  loadLogs: (limit?: number) => Promise<void>;
  setToast: (msg: string | null) => void;
  clearError: () => void;
}

export const useAppStore = create<AppState>((set, get) => ({
  page: "overview",
  setPage: (p) => set({ page: p }),

  overview: null,
  accounts: [],
  logs: [],
  settings: {},

  loading: false,
  error: null,
  toast: null,

  refresh: async () => {
    set({ loading: true, error: null });
    try {
      const [overview, accounts] = await Promise.all([
        api.overview(),
        api.accounts(),
      ]);
      set({ overview, accounts: accounts.accounts, loading: false });
    } catch (e) {
      set({ loading: false, error: (e as Error).message });
    }
    // 日志与设置不阻塞首屏
    get()
      .loadLogs(100)
      .catch(() => undefined);
    api
      .settings()
      .then((r) => set({ settings: r.settings }))
      .catch(() => undefined);
  },

  loadLogs: async (limit = 100) => {
    try {
      const r = await api.logs(limit);
      set({ logs: r.logs });
    } catch (e) {
      set({ error: (e as Error).message });
    }
  },

  setToast: (msg) => {
    set({ toast: msg });
    if (msg) {
      window.setTimeout(() => {
        if (get().toast === msg) set({ toast: null });
      }, 2600);
    }
  },

  clearError: () => set({ error: null }),
}));
