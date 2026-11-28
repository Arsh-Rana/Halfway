import { create } from "zustand";
import { ArchiveOverview, Direction, OperationMode, ProgressEvent, RecoveryReport } from "./types";

interface FoldStore {
  direction: Direction;
  mode: OperationMode;
  theme: "dark" | "light";
  archivePath: string;
  destDir: string;
  sourceDir: string;
  useRecycleBin: boolean;
  enableDedup: boolean;
  overview: ArchiveOverview | null;
  selectedIndices: Set<number>;
  recoveryReport: RecoveryReport | null;
  progress: ProgressEvent | null;
  isRunning: boolean;
  statusMessage: string;
  showDestructiveConfirm: boolean;

  setDirection: (d: Direction) => void;
  setMode: (m: OperationMode) => void;
  toggleTheme: () => void;
  setArchivePath: (p: string) => void;
  setDestDir: (p: string) => void;
  setSourceDir: (p: string) => void;
  setUseRecycleBin: (v: boolean) => void;
  setEnableDedup: (v: boolean) => void;
  setOverview: (o: ArchiveOverview | null) => void;
  toggleEntry: (idx: number) => void;
  setRecoveryReport: (r: RecoveryReport | null) => void;
  setProgress: (p: ProgressEvent | null) => void;
  setIsRunning: (b: boolean) => void;
  setStatusMessage: (s: string) => void;
  setShowDestructiveConfirm: (b: boolean) => void;
}

export const useFoldStore = create<FoldStore>((set) => ({
  direction: "extract",
  mode: "Safe",
  theme: "dark",
  archivePath: "",
  destDir: "",
  sourceDir: "",
  useRecycleBin: true,
  enableDedup: true,
  overview: null,
  selectedIndices: new Set<number>(),
  recoveryReport: null,
  progress: null,
  isRunning: false,
  statusMessage: "Drop an archive or folder to get started.",
  showDestructiveConfirm: false,

  setDirection: (direction) => set({ direction }),
  setMode: (mode) => set({ mode }),
  toggleTheme: () => set((s) => ({ theme: s.theme === "dark" ? "light" : "dark" })),
  setArchivePath: (archivePath) => set({ archivePath }),
  setDestDir: (destDir) => set({ destDir }),
  setSourceDir: (sourceDir) => set({ sourceDir }),
  setUseRecycleBin: (useRecycleBin) => set({ useRecycleBin }),
  setEnableDedup: (enableDedup) => set({ enableDedup }),
  setOverview: (overview) =>
    set({
      overview,
      selectedIndices: new Set(overview?.entries.map((e) => e.index) ?? []),
    }),
  toggleEntry: (idx) =>
    set((s) => {
      const next = new Set(s.selectedIndices);
      if (next.has(idx)) next.delete(idx);
      else next.add(idx);
      return { selectedIndices: next };
    }),
  setRecoveryReport: (recoveryReport) => set({ recoveryReport }),
  setProgress: (progress) => set({ progress }),
  setIsRunning: (isRunning) => set({ isRunning }),
  setStatusMessage: (statusMessage) => set({ statusMessage }),
  setShowDestructiveConfirm: (showDestructiveConfirm) => set({ showDestructiveConfirm }),
}));
