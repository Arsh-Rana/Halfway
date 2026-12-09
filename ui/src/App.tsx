import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Archive,
  ArrowLeft,
  Check,
  Download,
  FolderOutput,
  Pause,
  Play,
  RefreshCw,
  RotateCcw,
  Settings,
  X,
} from "lucide-react";
import {
  Badge,
  Button,
  Card,
  DropZone,
  FileStatusGlyph,
  FreedCounter,
  HoldToConfirmButton,
  JournalIndicator,
  ModeSegmentedControl,
  Mono,
  ProfileSwitcher,
  ProgressBar,
  ResumeCard,
  SpaceBar,
  detectMagicFromBytes,
} from "./components";
import { STRINGS } from "./strings";
import { formatBytes, friendlyErrorMessage } from "./utils/formatBytes";
import { applyDemoFromQuery } from "./demoFixtures";
import { useFoldStore } from "./store";
import {
  ArchiveOverview,
  DropInspectionResult,
  DroppedItemInfo,
  OperationMode,
  ProfileCatalog,
  ProgressEvent,
  RecoveryReport,
  Screen,
  SpaceSaverProbeResult,
  StartupRecoveryInfo,
  ThemePreference,
  UpdateCheckResult,
} from "./types";

const SCREEN_TITLES: Record<Screen, string> = {
  home: STRINGS.screens.home,
  preflight: STRINGS.screens.preflight,
  progress: STRINGS.screens.progress,
  resume: STRINGS.screens.resume,
  done: STRINGS.screens.done,
  settings: STRINGS.screens.settings,
};

export default function App() {
  const store = useFoldStore();
  const [nativeDragOver, setNativeDragOver] = useState(false);
  const [pausedReason, setPausedReason] = useState<string | null>(null);
  const [intentRejection, setIntentRejection] = useState<{ name: string; reason: string } | null>(
    null
  );
  const [showManualPaths, setShowManualPaths] = useState(false);
  const [isCompactPhone, setIsCompactPhone] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth <= 600 : false
  );
  const listParentRef = useRef<HTMLDivElement>(null);

  const entries = store.overview?.entries ?? [];
  const rowHeight = isCompactPhone ? 36 : 28;
  const rowVirtualizer = useVirtualizer({
    count: entries.length,
    getScrollElement: () => listParentRef.current,
    estimateSize: () => rowHeight,
    overscan: 10,
  });

  function navigateTo(nextScreen: Screen) {
    if (useFoldStore.getState().screen === nextScreen) return;
    store.setScreen(nextScreen, true);
    if (typeof window !== "undefined") {
      window.history.pushState({ screen: nextScreen }, "");
    }
  }

  function handleBack() {
    if (store.screen === "home") return;
    if (typeof window !== "undefined" && window.history.state?.screen) {
      window.history.back();
    } else {
      store.goBackScreen();
    }
  }

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", store.theme);
  }, [store.theme]);

  useEffect(() => {
    const mqTheme = window.matchMedia("(prefers-color-scheme: light)");
    const onThemeChange = () => store.syncSystemTheme();
    mqTheme.addEventListener("change", onThemeChange);

    const onResize = () => setIsCompactPhone(window.innerWidth <= 600);
    window.addEventListener("resize", onResize);

    const onPopState = () => {
      store.goBackScreen();
    };
    window.addEventListener("popstate", onPopState);

    return () => {
      mqTheme.removeEventListener("change", onThemeChange);
      window.removeEventListener("resize", onResize);
      window.removeEventListener("popstate", onPopState);
    };
  }, []);

  useEffect(() => {
    const isDemo = applyDemoFromQuery();
    if (isDemo) return;

    let unlistenProgress: (() => void) | null = null;
    let unlistenJobState: (() => void) | null = null;
    let unlistenIntent: (() => void) | null = null;
    let unlistenDragDrop: (() => void) | null = null;

    try {
      listen<ProgressEvent>("fold://progress", (event) => {
        store.setProgress(event.payload);
      })
        .then((fn) => {
          unlistenProgress = fn;
        })
        .catch(() => {});

      listen<{ state: string; reason?: string | null }>("fold://job-state", (event) => {
        const { state, reason } = event.payload;
        if (state === "running") {
          setPausedReason(null);
          store.setIsRunning(true);
          navigateTo("progress");
        } else {
          store.setIsRunning(false);
          if (state === "paused") {
            setPausedReason(reason ?? "Paused safely.");
            if (reason) store.setStatusMessage(reason);
            invoke<StartupRecoveryInfo | null>("check_startup_recovery")
              .then((info) => {
                if (info) {
                  store.setStartupRecovery(info);
                  navigateTo("resume");
                }
              })
              .catch(() => {});
          } else if (state === "finished") {
            setPausedReason(null);
            store.setStartupRecovery(null);
            store.setRecoveryReport(null);
          }
        }
      })
        .then((fn) => {
          unlistenJobState = fn;
        })
        .catch(() => {});

      listen<{ uri: string; display_name: string }>("fold://incoming-intent", (event) => {
        void handleIncomingIntent(event.payload.uri, event.payload.display_name);
      })
        .then((fn) => {
          unlistenIntent = fn;
        })
        .catch(() => {});
    } catch {
      // Ignore outside Tauri runtime
    }

    try {
      getCurrentWebview()
        .onDragDropEvent((event) => {
          if (event.payload.type === "enter" || event.payload.type === "over") {
            setNativeDragOver(true);
          } else if (event.payload.type === "leave") {
            setNativeDragOver(false);
          } else if (event.payload.type === "drop") {
            setNativeDragOver(false);
            if (event.payload.paths.length > 0) {
              void handlePathsDropped(event.payload.paths);
            }
          }
        })
        .then((fn) => {
          unlistenDragDrop = fn;
        })
        .catch(() => {});
    } catch {
      // Ignore outside Tauri runtime
    }

    try {
      invoke<ProfileCatalog>("get_profiles_catalog")
        .then((cat) => {
          store.setProfileCatalog(cat);
          try {
            const seen = window.localStorage?.getItem("halfway-profile-onboarded");
            if (!seen && cat.profiles.length === 1) {
              store.setShowProfileOnboarding(true);
            }
          } catch {
            // Ignore restricted storage
          }
          return invoke<StartupRecoveryInfo | null>("check_startup_recovery", {
            profileId: cat.active_profile_id,
          });
        })
        .then((info) => {
          if (info) {
            store.setStartupRecovery(info);
            navigateTo("resume");
          }
        })
        .catch(() => {});

      invoke<{ uri: string; display_name: string } | null>("take_pending_intent")
        .then((intent) => {
          if (intent) {
            void handleIncomingIntent(intent.uri, intent.display_name);
          }
        })
        .catch(() => {});

      if (
        typeof window !== "undefined" &&
        "__TAURI_INTERNALS__" in window &&
        useFoldStore.getState().autoCheckUpdates
      ) {
        void runCheckForUpdate(true);
      }
    } catch {
      // Ignore outside Tauri runtime
    }

    return () => {
      unlistenProgress?.();
      unlistenJobState?.();
      unlistenIntent?.();
      unlistenDragDrop?.();
    };
  }, []);

  async function handleIncomingIntent(uri: string, displayName: string) {
    setIntentRejection(null);
    store.setDirection("extract");
    store.setArchivePath(uri);
    try {
      const overview = await invoke<ArchiveOverview>("inspect_archive", {
        archivePath: uri,
      });
      store.setOverview(overview);
      const startupRec = await invoke<StartupRecoveryInfo | null>("get_recovery_info", {
        archivePath: uri,
        targetDir: store.destDir,
      }).catch(() => null);
      store.setStartupRecovery(startupRec);
      store.setStatusMessage(
        overview.dry_run
          ? `${displayName}: ${overview.dry_run.preflight_summary}`
          : `${displayName}: ${overview.format}, ${overview.entries.length} entries`
      );
      navigateTo(startupRec ? "resume" : "preflight");
    } catch (err) {
      const reason = String(err);
      setIntentRejection({ name: displayName || uri, reason });
      store.setOverview(null);
      store.setStatusMessage(reason);
      store.setScreen("home", false);
    }
  }

  async function handleInspect() {
    if (store.direction === "compress") {
      if (!store.sourceDir.trim()) return;
      await handlePathsDropped([store.sourceDir.trim()]);
      return;
    }
    if (!store.archivePath.trim()) return;
    try {
      const overview = await invoke<ArchiveOverview>("inspect_archive", {
        archivePath: store.archivePath,
      });
      store.setOverview(overview);
      const startupRec = await invoke<StartupRecoveryInfo | null>("get_recovery_info", {
        archivePath: store.archivePath,
        targetDir: store.destDir,
      }).catch(() => null);
      store.setStartupRecovery(startupRec);
      const rec = await invoke<RecoveryReport>("check_recovery", {
        archivePath: store.archivePath,
      });
      store.setRecoveryReport(rec);
      store.setStatusMessage(
        overview.dry_run
          ? `${overview.dry_run.preflight_summary} (${overview.format}, ${overview.entries.length} entries)`
          : `${overview.format}, ${overview.entries.length} entries — ${overview.capabilities.notes}`
      );
      navigateTo(startupRec ? "resume" : "preflight");
    } catch (err) {
      store.setStatusMessage(`Inspect error: ${String(err)}`);
    }
  }

  async function handleProbePath(targetPath: string) {
    if (!targetPath.trim()) {
      store.setSpaceSaverProbe(null);
      return;
    }
    try {
      const probe = await invoke<SpaceSaverProbeResult>("probe_space_saver", {
        targetPath,
      });
      store.setSpaceSaverProbe(probe);
    } catch {
      // Ignore invalid or non-existent paths while typing
    }
  }

  async function executeJob() {
    if (store.direction === "extract") {
      if (!store.archivePath.trim() || !store.destDir.trim()) {
        const msg = "Please specify both an archive path and a destination folder.";
        store.setJobError(msg);
        store.setStatusMessage(msg);
        return;
      }
    } else {
      if (!store.sourceDir.trim() || !store.archivePath.trim()) {
        const msg = STRINGS.preflight.missingTarget;
        store.setJobError(msg);
        store.setStatusMessage(msg);
        return;
      }
    }

    setPausedReason(null);
    store.setJobError(null);
    store.setIsRunning(true);
    store.setProgress(null);
    store.resetFileStatuses();
    navigateTo("progress");

    const archName =
      store.archivePath.split(/[/\\]/).pop() ||
      store.droppedItems[0]?.name ||
      "Files";

    try {
      if (store.direction === "extract") {
        const sel =
          store.overview && store.selectedIndices.size < store.overview.entries.length
            ? Array.from(store.selectedIndices)
            : null;
        const summary = await invoke<{
          extracted_count: number;
          total_entries: number;
          bytes_extracted: number;
          bytes_freed: number;
          cancelled: boolean;
          duplicates_linked: number;
        }>("run_extract", {
          archivePath: store.archivePath,
          destDir: store.destDir,
          mode: store.mode,
          selectedIndices: sel,
          enableDedup: store.enableDedup,
          profileId: store.activeProfileId,
        });
        store.setLastSummary({
          direction: "extract",
          count: summary.extracted_count,
          total: summary.total_entries || entries.length || summary.extracted_count,
          bytesFreed: summary.bytes_freed,
          bytesProcessed: summary.bytes_extracted,
          duplicatesLinked: summary.duplicates_linked ?? 0,
          cancelled: summary.cancelled,
          archiveName: archName,
          targetPath: store.destDir,
        });
        store.setStatusMessage(
          summary.cancelled
            ? `${STRINGS.progress.paused}. ${summary.extracted_count} done, ${formatBytes(summary.bytes_freed)} freed.`
            : `${STRINGS.done.openSuccess}. ${formatBytes(summary.bytes_freed)} freed.`
        );
        if (!summary.cancelled) {
          invoke<ProfileCatalog>("record_profile_recent", {
            profileId: store.activeProfileId,
            item: {
              path: store.archivePath,
              name: archName,
              direction: "extract",
              bytes_saved: summary.bytes_freed,
              timestamp_ms: Date.now(),
            },
          })
            .then(store.setProfileCatalog)
            .catch(() => {});
          navigateTo("done");
        }
      } else {
        const summary = await invoke<{
          packed_count: number;
          total_sources: number;
          archive_bytes: number;
          bytes_freed: number;
          cancelled: boolean;
        }>("run_compress", {
          sourceDir: store.sourceDir,
          archivePath: store.archivePath,
          mode: store.mode,
          useRecycleBin: store.useRecycleBin,
          compressionLevel: 6,
          profileId: store.activeProfileId,
        });
        store.setLastSummary({
          direction: "compress",
          count: summary.packed_count,
          total: summary.total_sources || summary.packed_count,
          bytesFreed: summary.bytes_freed,
          bytesProcessed: summary.archive_bytes,
          duplicatesLinked: 0,
          cancelled: summary.cancelled,
          archiveName: archName,
          targetPath: store.archivePath,
        });
        store.setStatusMessage(
          summary.cancelled
            ? `${STRINGS.progress.paused}. ${summary.packed_count} done, ${formatBytes(summary.bytes_freed)} freed.`
            : `${STRINGS.done.compressSuccess}. ${formatBytes(summary.bytes_freed)} freed.`
        );
        if (!summary.cancelled) {
          invoke<ProfileCatalog>("record_profile_recent", {
            profileId: store.activeProfileId,
            item: {
              path: store.archivePath,
              name: archName,
              direction: "compress",
              bytes_saved: summary.bytes_freed,
              timestamp_ms: Date.now(),
            },
          })
            .then(store.setProfileCatalog)
            .catch(() => {});
          navigateTo("done");
        }
      }
    } catch (err) {
      const msg = friendlyErrorMessage(err);
      store.setJobError(msg);
      store.setStatusMessage(msg);
    } finally {
      store.setIsRunning(false);
    }
  }

  async function handleResume() {
    const rec = store.startupRecovery;
    const archivePath = rec?.archive_path || store.archivePath;
    const targetDir =
      rec?.target_dir || (store.direction === "extract" ? store.destDir : store.sourceDir);
    const direction = (rec?.direction || store.direction) as "extract" | "compress";
    const total = rec ? rec.completed_count + rec.remaining_count : entries.length;

    setPausedReason(null);
    store.setIsRunning(true);
    store.resetFileStatuses();
    navigateTo("progress");
    try {
      if (direction === "extract") {
        const summary = await invoke<{
          extracted_count: number;
          total_entries: number;
          bytes_extracted: number;
          bytes_freed: number;
          cancelled: boolean;
          duplicates_linked: number;
        }>("run_resume_extract", {
          archivePath,
          destDir: targetDir,
        });
        if (!summary.cancelled) {
          store.setStartupRecovery(null);
          store.setRecoveryReport(null);
          store.setLastSummary({
            direction: "extract",
            count: summary.extracted_count,
            total: summary.total_entries || total,
            bytesFreed: summary.bytes_freed,
            bytesProcessed: summary.bytes_extracted,
            duplicatesLinked: summary.duplicates_linked ?? 0,
            cancelled: false,
            archiveName: rec?.archive_name || "Archive",
            targetPath: targetDir,
          });
          store.setStatusMessage("Resumed and completed.");
          navigateTo("done");
        }
      } else {
        const summary = await invoke<{
          packed_count: number;
          total_sources: number;
          archive_bytes: number;
          bytes_freed: number;
          cancelled: boolean;
        }>("run_resume_compress", {
          sourceDir: targetDir,
          archivePath,
        });
        if (!summary.cancelled) {
          store.setStartupRecovery(null);
          store.setRecoveryReport(null);
          store.setLastSummary({
            direction: "compress",
            count: summary.packed_count,
            total: summary.total_sources || total,
            bytesFreed: summary.bytes_freed,
            bytesProcessed: summary.archive_bytes,
            duplicatesLinked: 0,
            cancelled: false,
            archiveName: rec?.archive_name || "Archive",
            targetPath: archivePath,
          });
          store.setStatusMessage("Resumed and completed.");
          navigateTo("done");
        }
      }
    } catch (err) {
      store.setStatusMessage(`Resume failed: ${String(err)}`);
    } finally {
      store.setIsRunning(false);
    }
  }

  async function handleStopAndKeep() {
    const rec = store.startupRecovery;
    const archivePath = rec?.archive_path || store.archivePath;
    if (!archivePath) return;
    store.setIsRunning(true);
    try {
      const kept = await invoke<number>("stop_and_keep_done", {
        archivePath,
        profileId: store.activeProfileId,
      });
      store.setStartupRecovery(null);
      store.setRecoveryReport(null);
      store.setLastSummary({
        direction: (rec?.direction as "extract" | "compress") ?? "extract",
        count: kept,
        total: rec ? rec.completed_count + rec.remaining_count : kept,
        bytesFreed: rec?.bytes_freed ?? 0,
        bytesProcessed: rec?.report.bytes_preserved ?? 0,
        duplicatesLinked: 0,
        cancelled: true,
        archiveName: rec?.archive_name || "Archive",
        targetPath: rec?.target_dir || store.destDir,
      });
      store.setStatusMessage(
        `Stopped cleanly. Kept ${kept} verified file(s); remaining entries intact.`
      );
      navigateTo("done");
    } catch (err) {
      store.setStatusMessage(`Stop failed: ${String(err)}`);
    } finally {
      store.setIsRunning(false);
    }
  }

  async function handlePause() {
    await invoke("pause_current_job");
  }

  async function handleCancel() {
    await invoke("cancel_current_job");
  }

  async function runCheckForUpdate(silent: boolean) {
    if (!silent) {
      store.setUpdateState("checking", "Checking GitHub Releases...");
    }
    try {
      const info = await invoke<UpdateCheckResult>("check_for_update");
      store.setUpdateResult(info);
      if (info.update_available) {
        const assetNote = info.asset_name
          ? `Package: ${info.asset_name}`
          : "No installer asset uploaded yet for this platform.";
        store.setUpdateState(
          "available",
          `Halfway ${info.tag_name} is available (installed v${info.current_version}). ${assetNote}`
        );
      } else if (!silent) {
        store.setUpdateState(
          "up_to_date",
          `Up to date (installed v${info.current_version}, latest ${info.tag_name}).`
        );
      }
    } catch (err) {
      if (!silent) {
        store.setUpdateState("error", `Update check failed: ${String(err)}`);
      }
    }
  }

  async function runInstallUpdate() {
    const info = store.updateInfo;
    if (!info?.asset_url || !info.asset_name) return;
    store.setUpdateState("installing", `Downloading ${info.asset_name}...`);
    try {
      const msg = await invoke<string>("install_update", {
        assetUrl: info.asset_url,
        assetName: info.asset_name,
      });
      if (msg.startsWith("NEEDS_PERMISSION:")) {
        store.setUpdateState("error", msg.replace("NEEDS_PERMISSION:", "").trim());
      } else {
        store.setUpdateState("available", msg);
      }
    } catch (err) {
      store.setUpdateState("error", `Update failed: ${String(err)}`);
    }
  }

  async function handlePathsDropped(paths: string[]) {
    if (paths.length === 0) return;
    try {
      const inspection = await invoke<DropInspectionResult>("inspect_dropped_paths", {
        paths,
      });
      store.setDropInspection(inspection);
      const firstArchive = inspection.items.find((i) => i.accepted && i.kind === "archive");
      if (firstArchive) {
        const startupRec = await invoke<StartupRecoveryInfo | null>("get_recovery_info", {
          archivePath: firstArchive.path,
          targetDir: store.destDir,
        }).catch(() => null);
        store.setStartupRecovery(startupRec);
        const rec = await invoke<RecoveryReport>("check_recovery", {
          archivePath: firstArchive.path,
        }).catch(() => null);
        if (rec) store.setRecoveryReport(rec);
        if (startupRec) {
          navigateTo("resume");
          return;
        }
      }
      if (inspection.overview?.dry_run) {
        store.setStatusMessage(inspection.overview.dry_run.preflight_summary);
      } else if (inspection.compress_dry_run) {
        store.setStatusMessage(inspection.compress_dry_run.summary);
      } else {
        const rejectedCount = inspection.items.filter((i) => !i.accepted).length;
        store.setStatusMessage(
          rejectedCount > 0
            ? `${rejectedCount} item(s) rejected.`
            : `${inspection.items.length} item(s) inspected.`
        );
      }
      if (inspection.items.some((i) => i.accepted)) {
        setIntentRejection(null);
        navigateTo("preflight");
      } else if (inspection.items.length > 0) {
        const firstRejected = inspection.items[0];
        setIntentRejection({
          name: firstRejected.name,
          reason: firstRejected.rejection_reason ?? "Cannot open selected item.",
        });
      }
    } catch (err) {
      store.setStatusMessage(`Inspect error: ${String(err)}`);
    }
  }

  function extractDialogPaths(picked: unknown): string[] {
    if (!picked) return [];
    const arr = Array.isArray(picked) ? picked : [picked];
    return arr
      .map((entry) => {
        if (typeof entry === "string") return entry.trim();
        if (entry && typeof entry === "object" && "path" in entry) {
          const p = (entry as { path?: unknown }).path;
          return typeof p === "string" ? p.trim() : "";
        }
        return "";
      })
      .filter((p) => p.length > 0);
  }

  async function handleFilesSelected(files: FileList, intent?: "extract" | "compress") {
    const nativePaths = Array.from(files)
      .map((f) => (f as File & { path?: string }).path)
      .filter((p): p is string => Boolean(p));
    if (nativePaths.length > 0) {
      await handlePathsDropped(nativePaths);
      return;
    }

    if ("__TAURI_INTERNALS__" in window) {
      store.setStatusMessage(
        "Could not read full path from browser picker; use Select archive or Select folder."
      );
      return;
    }

    const items: DroppedItemInfo[] = [];
    for (const f of Array.from(files)) {
      const head = new Uint8Array(await f.slice(0, 32).arrayBuffer());
      const magic = detectMagicFromBytes(head, f.name, f.size);
      const isCompressIntent = intent === "compress";
      const accepted =
        f.size > 0 &&
        (isCompressIntent
          ? magic.rejectionReason === null || !magic.isArchive
          : magic.isArchive
            ? magic.canExtract
            : intent === undefined && magic.rejectionReason === null);
      const rejectionReason =
        f.size === 0
          ? "File is empty (0 bytes)"
          : magic.rejectionReason ??
            (intent === "extract" && !magic.isArchive
              ? "Not an archive (unrecognized magic bytes)"
              : null);

      items.push({
        path: f.name,
        name: f.name,
        kind: magic.isArchive ? "archive" : "file",
        detected_type: magic.type,
        size: f.size,
        accepted,
        rejection_reason: rejectionReason,
      });
    }

    const firstAcceptedArchive = items.find((i) => i.accepted && i.kind === "archive");
    const compressAccepted = items.filter(
      (i) => i.accepted && (i.kind !== "archive" || intent === "compress")
    );
    const compressBytes = compressAccepted.reduce((acc, i) => acc + i.size, 0);
    const suggestedDirection = intent ?? (firstAcceptedArchive ? "extract" : "compress");

    store.setDropInspection({
      items,
      suggested_direction: suggestedDirection,
      overview: null,
      compress_dry_run:
        suggestedDirection === "compress" && compressAccepted.length > 0
          ? {
              file_count: compressAccepted.length,
              total_source_bytes: compressBytes,
              peak_bytes_space_saver: compressBytes,
              peak_bytes_normal: compressBytes * 2,
              summary: `${compressAccepted.length} files (${formatBytes(compressBytes)}), Space-saver peak ${formatBytes(compressBytes)} vs ${formatBytes(compressBytes * 2)} normal.`,
            }
          : null,
      space_saver_probe: null,
    });
    store.setStatusMessage(
      items.some((i) => !i.accepted)
        ? `${items.filter((i) => !i.accepted).length} item(s) rejected.`
        : `${items.length} item(s) ready. Review dry-run summary before starting.`
    );
    if (items.some((i) => i.accepted)) {
      navigateTo("preflight");
    }
  }

  function handleDrop(e: React.DragEvent<HTMLDivElement>) {
    e.preventDefault();
    setNativeDragOver(false);
    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      void handleFilesSelected(e.dataTransfer.files);
    }
  }

  const dryRun = store.overview?.dry_run ?? null;
  const compressDryRun = store.compressDryRun;
  const destructiveSentence =
    store.direction === "extract"
      ? store.mode === "SpaceSaver"
        ? "The archive will be shortened as files are verified. This cannot be undone."
        : "The archive will be deleted once all extracted files are verified. This cannot be undone."
      : store.mode === "SpaceSaver"
        ? "Each source file will be deleted after read-back verification inside the archive. This cannot be undone."
        : "Source files will be deleted after the finished archive is verified. This cannot be undone.";

  const pct =
    store.progress && store.progress.total > 0
      ? Math.round((store.progress.done / store.progress.total) * 100)
      : 0;

  const missingRequiredPaths =
    store.direction === "extract"
      ? !store.archivePath.trim() || !store.destDir.trim()
      : !store.sourceDir.trim() || !store.archivePath.trim();

  const hasBottomBar = store.screen !== "home" && store.screen !== "settings";

  return (
    <div
      className={`app-shell ${hasBottomBar ? "app-shell--with-bar" : ""}`.trim()}
      onDragOver={(e) => e.preventDefault()}
      onDrop={handleDrop}
    >
      <header className="topbar">
        <div className="brand">
          {store.screen !== "home" ? (
            <Button
              size="sm"
              variant="ghost"
              className="fold-icon-btn"
              aria-label="Go back"
              onClick={handleBack}
              icon={<ArrowLeft size={18} strokeWidth={1.5} />}
            />
          ) : (
            <svg
              className="brand-mark"
              width="22"
              height="22"
              viewBox="0 0 24 24"
              fill="none"
              aria-hidden="true"
            >
              <rect width="24" height="24" rx="6" fill="#F2EFE6" />
              <path d="M7 5H14.2L17 7.8V12H7V5Z" fill="#0B6B56" />
              <path d="M14.2 5V7.8H17L14.2 5Z" fill="#074A3B" />
              <rect
                x="7.6"
                y="12.6"
                width="8.8"
                height="5.8"
                stroke="#0B6B56"
                strokeWidth="1.2"
                strokeDasharray="2 1.6"
              />
            </svg>
          )}
          <h1>{SCREEN_TITLES[store.screen]}</h1>
          {store.screen === "preflight" && store.overview && (
            <Badge tone="accent">{store.overview.format}</Badge>
          )}
        </div>
        <div className="row">
          <ProfileSwitcher
            profiles={store.profiles}
            activeProfileId={store.activeProfileId}
            showOnboarding={store.showProfileOnboarding}
            onSelectProfile={(id) => {
              invoke<ProfileCatalog>("set_active_profile", { profileId: id })
                .then((cat) => {
                  store.setProfileCatalog(cat);
                  return invoke<StartupRecoveryInfo | null>("check_startup_recovery", {
                    profileId: cat.active_profile_id,
                  });
                })
                .then((info) => store.setStartupRecovery(info))
                .catch(() => {});
            }}
            onCreateProfile={(name, color) => {
              invoke<ProfileCatalog>("create_profile", { name, color })
                .then((cat) => {
                  store.setProfileCatalog(cat);
                  store.setStartupRecovery(null);
                })
                .catch(() => {});
            }}
            onRenameProfile={(id, newName) => {
              invoke<ProfileCatalog>("rename_profile", { profileId: id, newName })
                .then(store.setProfileCatalog)
                .catch(() => {});
            }}
            onDeleteProfile={(id) => {
              invoke<ProfileCatalog>("delete_profile", { profileId: id })
                .then(store.setProfileCatalog)
                .catch(() => {});
            }}
            onDismissOnboarding={() => {
              store.setShowProfileOnboarding(false);
              try {
                window.localStorage?.setItem("halfway-profile-onboarded", "1");
              } catch {
                // Ignore restricted storage
              }
            }}
          />
          <Button
            size="sm"
            variant={store.screen === "settings" ? "primary" : "ghost"}
            className="fold-icon-btn"
            aria-label="Open settings"
            onClick={() =>
              store.screen === "settings" ? handleBack() : navigateTo("settings")
            }
            icon={<Settings size={18} strokeWidth={1.5} />}
          />
        </div>
      </header>

      <main className="app-main">
        {store.screen === "home" && (
          <>
            <div className="mode-switch-bar" role="group" aria-label="Choose what to do">
              <Button
                size="sm"
                variant={store.direction === "extract" ? "primary" : "ghost"}
                icon={<FolderOutput size={16} strokeWidth={1.5} />}
                onClick={() => store.setDirection("extract")}
              >
                {STRINGS.directions.open}
              </Button>
              <Button
                size="sm"
                variant={store.direction === "compress" ? "primary" : "ghost"}
                icon={<Archive size={16} strokeWidth={1.5} />}
                onClick={() => store.setDirection("compress")}
              >
                {STRINGS.directions.compress}
              </Button>
            </div>
            {intentRejection && (
              <Card
                tone="destructive"
                compact
                title="Cannot open file"
                headerRight={
                  <Button size="sm" variant="ghost" onClick={() => setIntentRejection(null)}>
                    Dismiss
                  </Button>
                }
              >
                <Mono truncate>{intentRejection.name}</Mono>
                <p className="body-sm">{intentRejection.reason}</p>
              </Card>
            )}

            {store.updateInfo?.update_available && (
              <Card
                tone="safe"
                compact
                title={`Update available: ${store.updateInfo.tag_name}`}
                headerRight={<Badge tone="accent">{store.updateInfo.platform}</Badge>}
              >
                <Mono truncate>
                  {store.updateMessage ||
                    `Installed v${store.updateInfo.current_version} -> ${store.updateInfo.tag_name}`}
                </Mono>
                <div className="row wrap">
                  {store.updateInfo.asset_url && store.updateInfo.asset_name && (
                    <Button
                      size="sm"
                      variant="primary"
                      disabled={store.updateStatus === "installing"}
                      icon={<Download size={16} strokeWidth={1.5} />}
                      onClick={() => void runInstallUpdate()}
                    >
                      {store.updateStatus === "installing"
                        ? "Downloading..."
                        : `Get ${store.updateInfo.platform === "android" ? "APK" : "Installer"}`}
                    </Button>
                  )}
                  <Button size="sm" onClick={() => navigateTo("settings")}>
                    Details
                  </Button>
                </div>
              </Card>
            )}

            {store.startupRecovery && (
              <Card tone="caution" compact title={STRINGS.home.interruptedTitle}>
                <p className="body-sm">
                  {store.startupRecovery.report.plain_language_summary}
                </p>
                <Button
                  size="sm"
                  variant="caution"
                  icon={<RotateCcw size={16} strokeWidth={1.5} />}
                  onClick={() => navigateTo("resume")}
                >
                  {STRINGS.home.openRecoveryBtn(store.startupRecovery.archive_name)}
                </Button>
              </Card>
            )}

            <DropZone
              direction={store.direction}
              onFilesSelected={(files, intent) => void handleFilesSelected(files, intent)}
              onPickExtractArchive={() => {
                void openDialog({
                  multiple: false,
                  directory: false,
                  title: "Select archive to extract",
                })
                  .then((picked) => {
                    const list = extractDialogPaths(picked);
                    if (list.length > 0) {
                      void handlePathsDropped(list);
                    }
                  })
                  .catch((err) => {
                    setIntentRejection({
                      name: "File picker",
                      reason: String(err),
                    });
                  });
              }}
              onPickCompressFolder={() => {
                void openDialog({
                  multiple: false,
                  directory: true,
                  title: "Select folder to compress",
                })
                  .then((picked) => {
                    const list = extractDialogPaths(picked);
                    if (list.length > 0) {
                      void handlePathsDropped(list);
                    }
                  })
                  .catch((err) => {
                    setIntentRejection({
                      name: "Folder picker",
                      reason: String(err),
                    });
                  });
              }}
              onPickCompressFiles={() => {
                void openDialog({
                  multiple: true,
                  directory: false,
                  title: "Select files to compress",
                })
                  .then((picked) => {
                    const list = extractDialogPaths(picked);
                    if (list.length > 0) {
                      void handlePathsDropped(list);
                    }
                  })
                  .catch((err) => {
                    setIntentRejection({
                      name: "File picker",
                      reason: String(err),
                    });
                  });
              }}
              externalDragOver={nativeDragOver}
              disabled={store.isRunning}
            />

            <div className="manual-toggle-row">
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setShowManualPaths((v) => !v)}
              >
                {showManualPaths ? STRINGS.home.manualClose : STRINGS.home.manualOpen}
              </Button>
            </div>

            {showManualPaths && (
              <Card compact>
                <div className="field">
                  <label className="field__label" htmlFor="home-archive-path">
                    {store.direction === "extract"
                      ? STRINGS.home.sourceLabelOpen
                      : STRINGS.home.destLabelCompress}
                  </label>
                  <input
                    id="home-archive-path"
                    type="text"
                    className="input mono"
                    placeholder={
                      store.direction === "extract"
                        ? "/sdcard/Download/bundle.zip"
                        : "/sdcard/Download/files.zip"
                    }
                    value={store.archivePath}
                    onChange={(e) => store.setArchivePath(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label className="field__label" htmlFor="home-target-path">
                    {store.direction === "extract"
                      ? STRINGS.home.destLabelOpen
                      : STRINGS.home.sourceLabelCompress}
                  </label>
                  <input
                    id="home-target-path"
                    type="text"
                    className="input mono"
                    placeholder={
                      store.direction === "extract" ? "/sdcard/Opened" : "/sdcard/Documents"
                    }
                    value={store.direction === "extract" ? store.destDir : store.sourceDir}
                    onChange={(e) =>
                      store.direction === "extract"
                        ? store.setDestDir(e.target.value)
                        : store.setSourceDir(e.target.value)
                    }
                  />
                </div>
                <Button
                  variant="primary"
                  disabled={
                    store.isRunning ||
                    !(store.direction === "extract"
                      ? store.archivePath.trim()
                      : store.sourceDir.trim())
                  }
                  onClick={() => void handleInspect()}
                >
                  {STRINGS.home.inspectBtn}
                </Button>
              </Card>
            )}

            {(() => {
              const activeProfile = store.profiles.find((p) => p.id === store.activeProfileId);
              const recents = activeProfile?.recent_files ?? [];
              if (recents.length === 0) return null;
              return (
                <Card title={STRINGS.home.recentTitle} compact>
                  <div className="dropped-list">
                    {recents.slice(0, 5).map((r) => (
                      <div key={r.path} className="dropped-row">
                        <Mono truncate className="dropped-row__name">
                          {r.name}
                        </Mono>
                        <Mono muted className="dropped-row__type">
                          {r.direction === "extract"
                            ? STRINGS.directions.open
                            : STRINGS.directions.compress}
                        </Mono>
                        <Mono muted className="dropped-row__size">
                          {formatBytes(r.bytes_saved)}
                        </Mono>
                      </div>
                    ))}
                  </div>
                </Card>
              );
            })()}
          </>
        )}

        {store.screen === "preflight" && (
          <>
            {store.droppedItems.length > 0 && (
              <Card
                title={`Selected (${store.droppedItems.length})`}
                compact
                headerRight={
                  <Button size="sm" variant="ghost" onClick={store.clearDropped} disabled={store.isRunning}>
                    Clear
                  </Button>
                }
              >
                <div className="dropped-list">
                  {store.droppedItems.map((item) => (
                    <div key={`${item.path}-${item.name}`} className="dropped-row">
                      <Mono truncate className="dropped-row__name">
                        {item.name}
                      </Mono>
                      <Mono muted className="dropped-row__type">
                        {item.detected_type}
                      </Mono>
                      {!item.accepted && item.rejection_reason && (
                        <span
                          className="dropped-row__reason fold-mono fold-mono--truncate"
                          title={item.rejection_reason}
                        >
                          {item.rejection_reason}
                        </span>
                      )}
                      <Mono muted className="dropped-row__size">
                        {formatBytes(item.size)}
                      </Mono>
                    </div>
                  ))}
                </div>
              </Card>
            )}

            <Card title="Storage check" compact>
              {(dryRun?.preflight_summary || compressDryRun?.summary) && (
                <p className="body-sm">
                  {dryRun ? dryRun.preflight_summary : compressDryRun?.summary}
                </p>
              )}
              <div className="dry-run-grid">
                <div className="dry-run-cell">
                  <span className="field__label">Files</span>
                  <Mono>
                    {String(dryRun ? dryRun.file_count : compressDryRun?.file_count ?? entries.length)}
                  </Mono>
                </div>
                <div className="dry-run-cell">
                  <span className="field__label">
                    {store.direction === "extract" ? "Archive / Extracted" : "Source size"}
                  </span>
                  <Mono>
                    {dryRun
                      ? `${formatBytes(dryRun.archive_bytes)} / ${formatBytes(dryRun.total_uncompressed)}`
                      : formatBytes(compressDryRun?.total_source_bytes ?? 0)}
                  </Mono>
                </div>
                <div className="dry-run-cell">
                  <span className="field__label">
                    {store.direction === "extract" ? "Free space needed" : "Peak space"}
                  </span>
                  <Mono>
                    {dryRun
                      ? `${formatBytes(dryRun.needs_extra_free_bytes)} extra (${formatBytes(dryRun.space_needed_space_saver)} min)`
                      : formatBytes(compressDryRun?.peak_bytes_space_saver ?? 0)}
                  </Mono>
                </div>
                <div className="dry-run-cell">
                  <span className="field__label">
                    {store.direction === "extract" ? "Space saved" : "Halfway vs normal"}
                  </span>
                  <Mono>
                    {dryRun
                      ? `${formatBytes(dryRun.saves_bytes_vs_normal)} (${formatBytes(dryRun.peak_bytes_space_saver)} vs ${formatBytes(dryRun.peak_bytes_normal)})`
                      : `${formatBytes(compressDryRun?.peak_bytes_space_saver ?? 0)} vs ${formatBytes(compressDryRun?.peak_bytes_normal ?? 0)}`}
                  </Mono>
                </div>
              </div>
            </Card>

            <Card title="Options" compact>
              <div className="field">
                <span className="field__label">Mode</span>
                <ModeSegmentedControl
                  value={store.mode}
                  onChange={store.setMode}
                  direction={store.direction}
                  spaceSaverProbe={store.spaceSaverProbe}
                  disabled={store.isRunning}
                />
              </div>

              <div className="field">
                <label className="field__label" htmlFor="preflight-target">
                  {store.direction === "extract" ? "Destination folder" : "Output archive"}
                </label>
                <div className="row">
                  <input
                    id="preflight-target"
                    type="text"
                    className="input mono"
                    placeholder={store.direction === "extract" ? "Choose destination folder" : "bundle.zip"}
                    value={store.direction === "extract" ? store.destDir : store.archivePath}
                    onChange={(e) =>
                      store.direction === "extract"
                        ? store.setDestDir(e.target.value)
                        : store.setArchivePath(e.target.value)
                    }
                    onBlur={(e) => void handleProbePath(e.target.value)}
                  />
                  <Button
                    size="sm"
                    disabled={store.isRunning}
                    onClick={() => {
                      if (store.direction === "extract") {
                        void openDialog({
                          multiple: false,
                          directory: true,
                          title: "Select destination folder",
                        }).then((picked) => {
                          if (typeof picked === "string" && picked.trim()) {
                            store.setDestDir(picked);
                            void handleProbePath(picked);
                          }
                        });
                      } else {
                        void saveDialog({
                          defaultPath: store.archivePath || "archive.zip",
                          title: "Save output archive",
                        }).then((picked) => {
                          if (typeof picked === "string" && picked.trim()) {
                            store.setArchivePath(picked);
                            void handleProbePath(picked);
                          }
                        });
                      }
                    }}
                  >
                    Browse
                  </Button>
                </div>
              </div>

              <div className="options-row">
                {store.direction === "compress" ? (
                  <label className="checkbox">
                    <input
                      type="checkbox"
                      checked={store.useRecycleBin}
                      onChange={(e) => store.setUseRecycleBin(e.target.checked)}
                    />
                    <span>Use Recycle Bin</span>
                  </label>
                ) : (
                  <label className="checkbox">
                    <input
                      type="checkbox"
                      checked={store.enableDedup}
                      onChange={(e) => store.setEnableDedup(e.target.checked)}
                    />
                    <span>Deduplicate identical files</span>
                  </label>
                )}
              </div>

              {store.mode !== "Safe" && (
                <div className="destructive-summary">
                  <p className="destructive-summary__sentence">{destructiveSentence}</p>
                  <ul className="destructive-summary__list">
                    <li>
                      <span className="destructive-summary__key">Files</span>
                      <Mono>
                        {dryRun
                          ? dryRun.file_count.toLocaleString()
                          : String(entries.length || compressDryRun?.file_count || 0)}
                      </Mono>
                    </li>
                    <li>
                      <span className="destructive-summary__key">Size</span>
                      <Mono>
                        {dryRun
                          ? `${formatBytes(dryRun.archive_bytes)} / ${formatBytes(dryRun.total_uncompressed)}`
                          : formatBytes(compressDryRun?.total_source_bytes ?? 0)}
                      </Mono>
                    </li>
                    <li>
                      <span className="destructive-summary__key">Peak</span>
                      <Mono>
                        {dryRun
                          ? store.mode === "SpaceSaver"
                            ? `${formatBytes(dryRun.peak_bytes_space_saver)} vs ${formatBytes(dryRun.peak_bytes_normal)}`
                            : formatBytes(dryRun.peak_bytes_normal)
                          : formatBytes(compressDryRun?.peak_bytes_space_saver ?? 0)}
                      </Mono>
                    </li>
                  </ul>
                </div>
              )}
            </Card>
          </>
        )}

        {store.screen === "progress" && (
          <>
            <Card title="Progress" compact>
              <FreedCounter
                progress={store.progress}
                journalSeq={store.journalSeq}
                journalPulseKey={store.journalPulseKey}
                paused={Boolean(pausedReason)}
                pauseReason={pausedReason}
              />
              <SpaceBar
                progress={store.progress}
                totalJobBytes={
                  store.direction === "extract"
                    ? (store.overview?.dry_run?.archive_bytes ?? 0)
                    : (store.compressDryRun?.total_source_bytes ?? 0)
                }
                direction={store.direction}
              />
              <ProgressBar
                value={pct}
                tone={
                  store.jobError
                    ? "destructive"
                    : store.mode === "SpaceSaver"
                      ? "safe"
                      : "accent"
                }
                label={
                  store.jobError
                    ? STRINGS.progress.failed
                    : store.progress
                      ? STRINGS.progress.filesCount(store.progress.done, store.progress.total) +
                        ` (${pct}%)`
                      : store.isRunning
                        ? STRINGS.progress.starting
                        : STRINGS.progress.paused
                }
                readout={store.jobError || store.progress?.current_file || store.statusMessage}
              />
            </Card>

            <Card
              title={STRINGS.progress.itemsTitle(entries.length)}
              compact
              headerRight={
                <Mono muted>{STRINGS.progress.selectedCount(store.selectedIndices.size)}</Mono>
              }
            >
              <div
                ref={listParentRef}
                className="virtual-list virtual-list--phone"
                data-testid="virtual-file-list"
              >
                <div
                  style={{
                    height: `${rowVirtualizer.getTotalSize()}px`,
                    width: "100%",
                    position: "relative",
                  }}
                >
                  {rowVirtualizer.getVirtualItems().map((virtualRow) => {
                    const entry = entries[virtualRow.index];
                    const rowState = store.fileStatuses[entry.index] ?? {
                      status: "waiting" as const,
                    };
                    return (
                      <div
                        key={entry.index}
                        className="virtual-row"
                        style={{
                          position: "absolute",
                          top: 0,
                          left: 0,
                          width: "100%",
                          height: `${virtualRow.size}px`,
                          transform: `translateY(${virtualRow.start}px)`,
                        }}
                      >
                        <div className="entry-label">
                          <FileStatusGlyph status={rowState.status} />
                          <Mono truncate className="entry-name">
                            {entry.name}
                          </Mono>
                        </div>
                        {rowState.status === "failed" && rowState.reason ? (
                          <span
                            className="entry-reason fold-mono fold-mono--truncate"
                            title={rowState.reason}
                          >
                            {rowState.reason}
                          </span>
                        ) : (
                          <Mono muted className="entry-stage">
                            {rowState.status}
                          </Mono>
                        )}
                        <Mono muted className="entry-size">
                          {formatBytes(entry.uncompressed_size)}
                        </Mono>
                      </div>
                    );
                  })}
                </div>
              </div>
            </Card>
          </>
        )}

        {store.screen === "resume" && store.startupRecovery && (
          <ResumeCard
            recovery={store.startupRecovery}
            disabled={store.isRunning}
            hideActions
            onResume={() => void handleResume()}
            onStopAndKeep={() => void handleStopAndKeep()}
          />
        )}

        {store.screen === "done" && store.lastSummary && (
          <Card
            tone={store.lastSummary.cancelled ? "caution" : "safe"}
            title={
              store.lastSummary.cancelled
                ? STRINGS.done.stoppedCleanly
                : store.lastSummary.direction === "extract"
                  ? STRINGS.done.openSuccess
                  : STRINGS.done.compressSuccess
            }
          >
            <p className="body-sm">
              {store.lastSummary.cancelled
                ? `${store.lastSummary.count.toLocaleString()} checked file(s) kept.`
                : `${store.lastSummary.count.toLocaleString()} of ${store.lastSummary.total.toLocaleString()} file(s) checked and saved.`}
            </p>
            <div className="dry-run-grid">
              <div className="dry-run-cell">
                <span className="field__label">{STRINGS.done.filesDoneLabel}</span>
                <Mono>{`${store.lastSummary.count.toLocaleString()} / ${store.lastSummary.total.toLocaleString()}`}</Mono>
              </div>
              <div className="dry-run-cell">
                <span className="field__label">{STRINGS.done.spaceSavedLabel}</span>
                <Mono>{formatBytes(store.lastSummary.bytesFreed)}</Mono>
              </div>
              <div className="dry-run-cell">
                <span className="field__label">Total size</span>
                <Mono>{formatBytes(store.lastSummary.bytesProcessed)}</Mono>
              </div>
            </div>
            <div className="field">
              <span className="field__label">Saved at</span>
              <Mono block>{store.lastSummary.targetPath || store.lastSummary.archiveName}</Mono>
            </div>
          </Card>
        )}

        {store.screen === "settings" && (
          <>
            <Card title={STRINGS.settings.appearance} compact>
              <div className="field">
                <span className="field__label">{STRINGS.settings.themeLabel}</span>
                <div className="fold-settings-group" role="radiogroup" aria-label={STRINGS.settings.themeLabel}>
                  {(["system", "dark", "light"] as ThemePreference[]).map((pref) => (
                    <Button
                      key={pref}
                      variant={store.themePreference === pref ? "primary" : "default"}
                      onClick={() => store.setThemePreference(pref)}
                    >
                      {STRINGS.settings.themes[pref]}
                    </Button>
                  ))}
                </div>
              </div>
            </Card>

            <Card title={STRINGS.settings.defaults} compact>
              <div className="field">
                <span className="field__label">{STRINGS.settings.defaultMode}</span>
                <ModeSegmentedControl
                  value={store.defaultMode}
                  onChange={(m: OperationMode) => store.setDefaultMode(m)}
                  direction={store.direction}
                />
              </div>
              <div className="settings-list">
                <label className="checkbox">
                  <input
                    type="checkbox"
                    checked={store.enableDedup}
                    onChange={(e) => store.setEnableDedup(e.target.checked)}
                  />
                  <span>{STRINGS.preflight.dedupFiles}</span>
                </label>
                <label className="checkbox">
                  <input
                    type="checkbox"
                    checked={store.useRecycleBin}
                    onChange={(e) => store.setUseRecycleBin(e.target.checked)}
                  />
                  <span>{STRINGS.preflight.useRecycleBin}</span>
                </label>
              </div>
            </Card>

            <Card
              title={STRINGS.settings.updates}
              compact
              headerRight={
                <Badge tone={store.updateInfo?.update_available ? "accent" : "neutral"}>
                  {`v${store.updateInfo?.current_version ?? "0.7.0"}`}
                </Badge>
              }
            >
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={store.autoCheckUpdates}
                  onChange={(e) => store.setAutoCheckUpdates(e.target.checked)}
                />
                <span>{STRINGS.settings.autoCheck}</span>
              </label>
              <div className="row wrap">
                <Button
                  size="sm"
                  disabled={
                    store.updateStatus === "checking" || store.updateStatus === "installing"
                  }
                  icon={<RefreshCw size={16} strokeWidth={1.5} />}
                  onClick={() => void runCheckForUpdate(false)}
                >
                  {store.updateStatus === "checking"
                    ? STRINGS.settings.checking
                    : STRINGS.settings.checkNow}
                </Button>
                {store.updateInfo?.update_available &&
                  store.updateInfo.asset_url &&
                  store.updateInfo.asset_name && (
                    <Button
                      size="sm"
                      variant="primary"
                      disabled={store.updateStatus === "installing"}
                      icon={<Download size={16} strokeWidth={1.5} />}
                      onClick={() => void runInstallUpdate()}
                    >
                      {store.updateStatus === "installing"
                        ? "Downloading..."
                        : `Download & install (${store.updateInfo.tag_name})`}
                    </Button>
                  )}
              </div>
              {store.updateMessage && <Mono muted>{store.updateMessage}</Mono>}
            </Card>

            <p className="body-sm">{STRINGS.settings.storageNoteBody}</p>
          </>
        )}
        {!hasBottomBar && store.screen !== "home" && store.screen !== "settings" && (
          <footer className="app-footer">
            <Mono muted truncate>
              {store.statusMessage}
            </Mono>
            <JournalIndicator lastRecord={store.journalSeq} pulseKey={store.journalPulseKey} />
          </footer>
        )}
      </main>

      {hasBottomBar && (
        <div className="bottom-action-bar" role="region" aria-label="Primary actions">
          {store.screen === "preflight" &&
            (store.mode === "Safe" ? (
              <Button
                variant="primary"
                className="bottom-action-bar__primary"
                onClick={() => void executeJob()}
                disabled={store.isRunning || missingRequiredPaths}
                icon={<Play size={16} strokeWidth={1.5} />}
              >
                {store.direction === "extract"
                  ? STRINGS.preflight.startOpen
                  : STRINGS.preflight.startCompress}
              </Button>
            ) : (
              <HoldToConfirmButton
                className="bottom-action-bar__primary"
                label={`${STRINGS.preflight.holdToConfirm} (${STRINGS.modes[store.mode]})`}
                disabled={store.isRunning || missingRequiredPaths}
                onConfirm={() => void executeJob()}
              />
            ))}

          {store.screen === "progress" &&
            (store.jobError && !store.isRunning ? (
              <>
                <Button
                  className="bottom-action-bar__btn"
                  icon={<ArrowLeft size={16} strokeWidth={1.5} />}
                  onClick={() => {
                    store.setJobError(null);
                    handleBack();
                  }}
                >
                  {STRINGS.progress.backToCheck}
                </Button>
                <Button
                  variant="primary"
                  className="bottom-action-bar__primary"
                  icon={<RotateCcw size={16} strokeWidth={1.5} />}
                  onClick={() => void executeJob()}
                >
                  {STRINGS.progress.retryBtn}
                </Button>
              </>
            ) : (
              <>
                <Button
                  className="bottom-action-bar__btn"
                  disabled={!store.isRunning}
                  icon={<Pause size={16} strokeWidth={1.5} />}
                  onClick={() => void handlePause()}
                >
                  {STRINGS.progress.pauseBtn}
                </Button>
                <Button
                  variant="destructive"
                  className="bottom-action-bar__btn"
                  disabled={!store.isRunning}
                  icon={<X size={16} strokeWidth={1.5} />}
                  onClick={() => void handleCancel()}
                >
                  {STRINGS.progress.cancelBtn}
                </Button>
              </>
            ))}

          {store.screen === "resume" && store.startupRecovery && (
            <>
              <Button
                variant="caution"
                className="bottom-action-bar__primary"
                disabled={store.isRunning}
                icon={<RotateCcw size={16} strokeWidth={1.5} />}
                onClick={() => void handleResume()}
              >
                {STRINGS.resume.continueBtn}
              </Button>
              <Button
                className="bottom-action-bar__btn"
                disabled={store.isRunning}
                onClick={() => void handleStopAndKeep()}
              >
                {STRINGS.resume.stopKeepBtn}
              </Button>
            </>
          )}

          {store.screen === "done" && (
            <Button
              variant="primary"
              className="bottom-action-bar__primary"
              icon={<Check size={16} strokeWidth={1.5} />}
              onClick={store.clearDropped}
            >
              {STRINGS.done.doneBtn}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
