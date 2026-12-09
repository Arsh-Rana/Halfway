import { create } from "zustand";
import {
  ArchiveOverview,
  CompressDryRunInfo,
  Direction,
  DropInspectionResult,
  DroppedItemInfo,
  FileRowState,
  JobDoneSummary,
  OperationMode,
  Profile,
  ProfileCatalog,
  ProgressEvent,
  RecoveryReport,
  Screen,
  SpaceSaverProbeResult,
  StartupRecoveryInfo,
  ThemePreference,
  UpdateCheckResult,
  UpdateStatus,
} from "./types";

const AUTO_CHECK_KEY = "fold-auto-check-updates";

function loadAutoCheckPref(): boolean {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage.getItem(AUTO_CHECK_KEY) !== "false";
    }
  } catch {
    // Ignore storage access failures in restricted WebViews.
  }
  return true;
}

export function detectSystemTheme(): "dark" | "light" {
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return "dark";
}

export function defaultExtractDestDir(archivePath: string): string {
  const trimmed = archivePath.trim();
  if (!trimmed || trimmed.startsWith("content://")) return "";
  const lastSlash = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (lastSlash <= 0) return "";
  const dir = trimmed.slice(0, lastSlash);
  const sep = trimmed[lastSlash];
  const fileName = trimmed.slice(lastSlash + 1);
  if (!fileName) return "";
  const dotIdx = fileName.lastIndexOf(".");
  const stem = dotIdx > 0 ? fileName.slice(0, dotIdx) : fileName;
  return `${dir}${sep}${stem}`;
}

export function defaultCompressArchivePath(sourcePath: string): string {
  const trimmed = sourcePath.trim().replace(/[/\\]+$/, "");
  if (!trimmed || trimmed.startsWith("content://")) return "";
  const lastSlash = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (lastSlash <= 0) return "";
  const dir = trimmed.slice(0, lastSlash);
  const sep = trimmed[lastSlash];
  const name = trimmed.slice(lastSlash + 1);
  if (!name) return "";
  return `${dir}${sep}${name}.zip`;
}

interface FoldStore {
  screen: Screen;
  screenStack: Screen[];
  direction: Direction;
  mode: OperationMode;
  defaultMode: OperationMode;
  themePreference: ThemePreference;
  theme: "dark" | "light";
  archivePath: string;
  destDir: string;
  sourceDir: string;
  useRecycleBin: boolean;
  enableDedup: boolean;
  overview: ArchiveOverview | null;
  droppedItems: DroppedItemInfo[];
  compressDryRun: CompressDryRunInfo | null;
  spaceSaverProbe: SpaceSaverProbeResult | null;
  selectedIndices: Set<number>;
  fileStatuses: Record<number, FileRowState>;
  journalSeq: number | null;
  journalPulseKey: number;
  recoveryReport: RecoveryReport | null;
  startupRecovery: StartupRecoveryInfo | null;
  progress: ProgressEvent | null;
  isRunning: boolean;
  jobError: string | null;
  lastSummary: JobDoneSummary | null;
  statusMessage: string;
  autoCheckUpdates: boolean;
  updateInfo: UpdateCheckResult | null;
  updateStatus: UpdateStatus;
  updateMessage: string;

  profiles: Profile[];
  activeProfileId: string;
  showProfileOnboarding: boolean;
  fat32Warning: string | null;

  setProfileCatalog: (cat: ProfileCatalog) => void;
  setShowProfileOnboarding: (v: boolean) => void;
  setFat32Warning: (w: string | null) => void;

  setScreen: (screen: Screen, push?: boolean) => void;
  goBackScreen: () => Screen;
  setDirection: (d: Direction) => void;
  setMode: (m: OperationMode) => void;
  setDefaultMode: (m: OperationMode) => void;
  setThemePreference: (pref: ThemePreference) => void;
  syncSystemTheme: () => void;
  toggleTheme: () => void;
  setArchivePath: (p: string) => void;
  setDestDir: (p: string) => void;
  setSourceDir: (p: string) => void;
  setUseRecycleBin: (v: boolean) => void;
  setEnableDedup: (v: boolean) => void;
  setOverview: (o: ArchiveOverview | null) => void;
  setDropInspection: (res: DropInspectionResult) => void;
  clearDropped: () => void;
  setSpaceSaverProbe: (p: SpaceSaverProbeResult | null) => void;
  toggleEntry: (idx: number) => void;
  resetFileStatuses: () => void;
  setRecoveryReport: (r: RecoveryReport | null) => void;
  setStartupRecovery: (r: StartupRecoveryInfo | null) => void;
  setProgress: (p: ProgressEvent | null) => void;
  setIsRunning: (b: boolean) => void;
  setJobError: (err: string | null) => void;
  setLastSummary: (s: JobDoneSummary | null) => void;
  setStatusMessage: (s: string) => void;
  setAutoCheckUpdates: (v: boolean) => void;
  setUpdateResult: (info: UpdateCheckResult | null) => void;
  setUpdateState: (status: UpdateStatus, message: string) => void;
}

export const useFoldStore = create<FoldStore>((set, get) => ({
  screen: "home",
  screenStack: [],
  direction: "extract",
  mode: "Safe",
  defaultMode: "Safe",
  themePreference: "system",
  theme: detectSystemTheme(),
  archivePath: "",
  destDir: "",
  sourceDir: "",
  useRecycleBin: true,
  enableDedup: true,
  overview: null,
  droppedItems: [],
  compressDryRun: null,
  spaceSaverProbe: null,
  selectedIndices: new Set<number>(),
  fileStatuses: {},
  journalSeq: null,
  journalPulseKey: 0,
  recoveryReport: null,
  startupRecovery: null,
  progress: null,
  isRunning: false,
  jobError: null,
  lastSummary: null,
  statusMessage: "Drop an archive or folder to get started.",
  autoCheckUpdates: loadAutoCheckPref(),
  updateInfo: null,
  updateStatus: "idle",
  updateMessage: "",

  profiles: [
    {
      id: "just-me",
      name: "Just me",
      color: "#0B6B56",
      avatar: "J",
      created_at_ms: 0,
      settings: {
        theme: "system",
        default_mode: "Safe",
        enable_dedup: true,
        use_recycle_bin: true,
        auto_check_updates: true,
      },
      recent_files: [],
    },
  ],
  activeProfileId: "just-me",
  showProfileOnboarding: false,
  fat32Warning: null,

  setProfileCatalog: (cat) => {
    const active = cat.profiles.find((p) => p.id === cat.active_profile_id) ?? cat.profiles[0];
    const nextThemePref = active?.settings?.theme ?? get().themePreference;
    const resolvedTheme = nextThemePref === "system" ? detectSystemTheme() : nextThemePref;
    set({
      profiles: cat.profiles,
      activeProfileId: cat.active_profile_id,
      themePreference: nextThemePref,
      theme: resolvedTheme,
      defaultMode: active?.settings?.default_mode ?? "Safe",
      mode: active?.settings?.default_mode ?? "Safe",
      enableDedup: active?.settings?.enable_dedup ?? true,
      useRecycleBin: active?.settings?.use_recycle_bin ?? true,
      autoCheckUpdates: active?.settings?.auto_check_updates ?? true,
    });
  },
  setShowProfileOnboarding: (v) => set({ showProfileOnboarding: v }),
  setFat32Warning: (w) => set({ fat32Warning: w }),

  setScreen: (nextScreen, push = true) =>
    set((s) => {
      if (s.screen === nextScreen) return s;
      const nextStack = push ? [...s.screenStack, s.screen] : s.screenStack;
      return { screen: nextScreen, screenStack: nextStack };
    }),

  goBackScreen: () => {
    const { screenStack, screen } = get();
    if (screenStack.length === 0) {
      if (screen !== "home") {
        set({ screen: "home" });
        return "home";
      }
      return "home";
    }
    const prev = screenStack[screenStack.length - 1];
    set({ screen: prev, screenStack: screenStack.slice(0, -1) });
    return prev;
  },

  setDirection: (direction) => set({ direction }),
  setMode: (mode) => set({ mode }),
  setDefaultMode: (defaultMode) => set({ defaultMode, mode: defaultMode }),
  setThemePreference: (themePreference) =>
    set({
      themePreference,
      theme: themePreference === "system" ? detectSystemTheme() : themePreference,
    }),
  syncSystemTheme: () =>
    set((s) =>
      s.themePreference === "system" ? { theme: detectSystemTheme() } : s
    ),
  toggleTheme: () =>
    set((s) => {
      const next = s.theme === "dark" ? "light" : "dark";
      return { theme: next, themePreference: next };
    }),
  setArchivePath: (archivePath) => set({ archivePath }),
  setDestDir: (destDir) => set({ destDir }),
  setSourceDir: (sourceDir) => set({ sourceDir }),
  setUseRecycleBin: (useRecycleBin) => set({ useRecycleBin }),
  setEnableDedup: (enableDedup) => set({ enableDedup }),
  setOverview: (overview) =>
    set((s) => {
      const probe = overview?.space_saver_probe ?? null;
      const nextMode =
        probe && !probe.supported && s.mode === "SpaceSaver" ? "Safe" : s.mode;
      return {
        overview,
        compressDryRun: null,
        spaceSaverProbe: probe,
        mode: nextMode,
        selectedIndices: new Set(overview?.entries.map((e) => e.index) ?? []),
        fileStatuses: {},
      };
    }),
  setDropInspection: (res) =>
    set((s) => {
      const probe = res.space_saver_probe ?? res.overview?.space_saver_probe ?? null;
      const nextMode =
        probe && !probe.supported && s.mode === "SpaceSaver" ? "Safe" : s.mode;
      const firstArchive = res.items.find((i) => i.accepted && i.kind === "archive");
      const firstSource = res.items.find((i) => i.accepted && i.kind !== "archive");
      const nextArchivePath =
        res.suggested_direction === "extract" && firstArchive
          ? firstArchive.path
          : res.suggested_direction === "compress" && firstSource && !s.archivePath.trim()
            ? defaultCompressArchivePath(firstSource.path)
            : s.archivePath;
      const nextDestDir =
        res.suggested_direction === "extract" && firstArchive && !s.destDir.trim()
          ? defaultExtractDestDir(firstArchive.path)
          : s.destDir;
      return {
        droppedItems: res.items,
        direction: res.suggested_direction,
        overview: res.overview,
        compressDryRun: res.compress_dry_run,
        spaceSaverProbe: probe,
        mode: nextMode,
        archivePath: nextArchivePath,
        destDir: nextDestDir,
        sourceDir:
          res.suggested_direction === "compress" && firstSource
            ? firstSource.path
            : s.sourceDir,
        jobError: null,
        selectedIndices: new Set(res.overview?.entries.map((e) => e.index) ?? []),
        fileStatuses: {},
      };
    }),
  clearDropped: () =>
    set({
      droppedItems: [],
      overview: null,
      compressDryRun: null,
      spaceSaverProbe: null,
      archivePath: "",
      sourceDir: "",
      destDir: "",
      progress: null,
      jobError: null,
      fileStatuses: {},
      recoveryReport: null,
      lastSummary: null,
      screen: "home",
      screenStack: [],
      statusMessage: "Drop an archive or folder to get started.",
    }),
  setSpaceSaverProbe: (spaceSaverProbe) =>
    set((s) => ({
      spaceSaverProbe,
      mode:
        spaceSaverProbe && !spaceSaverProbe.supported && s.mode === "SpaceSaver"
          ? "Safe"
          : s.mode,
    })),
  toggleEntry: (idx) =>
    set((s) => {
      const next = new Set(s.selectedIndices);
      if (next.has(idx)) next.delete(idx);
      else next.add(idx);
      return { selectedIndices: next };
    }),
  resetFileStatuses: () => set({ fileStatuses: {} }),
  setRecoveryReport: (recoveryReport) => set({ recoveryReport }),
  setStartupRecovery: (startupRecovery) => set({ startupRecovery }),
  setProgress: (progress) =>
    set((s) => {
      if (!progress) {
        return { progress: null };
      }

      let nextStatuses = s.fileStatuses;
      if (progress.file_status) {
        const targetIndex =
          progress.entry_index ??
          s.overview?.entries.find((e) => e.name === progress.current_file)?.index ??
          null;
        if (targetIndex !== null) {
          nextStatuses = {
            ...s.fileStatuses,
            [targetIndex]: {
              status: progress.file_status,
              reason: progress.failure_reason ?? undefined,
            },
          };
        }
      }

      const nextSeq =
        progress.journal_seq !== undefined && progress.journal_seq !== null
          ? progress.journal_seq
          : s.journalSeq;
      const syncedNewRecord =
        progress.journal_seq !== undefined &&
        progress.journal_seq !== null &&
        progress.journal_seq !== s.journalSeq;

      return {
        progress,
        fileStatuses: nextStatuses,
        journalSeq: nextSeq,
        journalPulseKey: syncedNewRecord ? s.journalPulseKey + 1 : s.journalPulseKey,
      };
    }),
  setIsRunning: (isRunning) => set({ isRunning }),
  setJobError: (jobError) => set({ jobError }),
  setLastSummary: (lastSummary) => set({ lastSummary }),
  setStatusMessage: (statusMessage) => set({ statusMessage }),
  setAutoCheckUpdates: (autoCheckUpdates) => {
    try {
      window.localStorage?.setItem(AUTO_CHECK_KEY, autoCheckUpdates ? "true" : "false");
    } catch {
      // Ignore storage access failures.
    }
    set({ autoCheckUpdates });
  },
  setUpdateResult: (updateInfo) => set({ updateInfo }),
  setUpdateState: (updateStatus, updateMessage) => set({ updateStatus, updateMessage }),
}));
