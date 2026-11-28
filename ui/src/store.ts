import { create } from "zustand";
import {
  ArchiveOverview,
  Direction,
  FileRowState,
  OperationMode,
  ProgressEvent,
  RecoveryReport,
  SpaceSaverProbeResult,
} from "./types";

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
  spaceSaverProbe: SpaceSaverProbeResult | null;
  selectedIndices: Set<number>;
  fileStatuses: Record<number, FileRowState>;
  journalSeq: number | null;
  journalPulseKey: number;
  recoveryReport: RecoveryReport | null;
  progress: ProgressEvent | null;
  isRunning: boolean;
  statusMessage: string;

  setDirection: (d: Direction) => void;
  setMode: (m: OperationMode) => void;
  toggleTheme: () => void;
  setArchivePath: (p: string) => void;
  setDestDir: (p: string) => void;
  setSourceDir: (p: string) => void;
  setUseRecycleBin: (v: boolean) => void;
  setEnableDedup: (v: boolean) => void;
  setOverview: (o: ArchiveOverview | null) => void;
  setSpaceSaverProbe: (p: SpaceSaverProbeResult | null) => void;
  toggleEntry: (idx: number) => void;
  resetFileStatuses: () => void;
  setRecoveryReport: (r: RecoveryReport | null) => void;
  setProgress: (p: ProgressEvent | null) => void;
  setIsRunning: (b: boolean) => void;
  setStatusMessage: (s: string) => void;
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
  spaceSaverProbe: null,
  selectedIndices: new Set<number>(),
  fileStatuses: {},
  journalSeq: null,
  journalPulseKey: 0,
  recoveryReport: null,
  progress: null,
  isRunning: false,
  statusMessage: "Drop an archive or folder to get started.",

  setDirection: (direction) => set({ direction }),
  setMode: (mode) => set({ mode }),
  toggleTheme: () => set((s) => ({ theme: s.theme === "dark" ? "light" : "dark" })),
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
        spaceSaverProbe: probe,
        mode: nextMode,
        selectedIndices: new Set(overview?.entries.map((e) => e.index) ?? []),
        fileStatuses: {},
      };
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
  setStatusMessage: (statusMessage) => set({ statusMessage }),
}));
