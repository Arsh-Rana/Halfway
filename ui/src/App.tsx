import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Archive,
  FolderOutput,
  Moon,
  Pause,
  Play,
  Sun,
  X,
} from "lucide-react";
import {
  Badge,
  Button,
  Card,
  DropZone,
  FileStatusGlyph,
  HoldToConfirmButton,
  JournalIndicator,
  ModeSegmentedControl,
  Mono,
  ProgressBar,
  ResumeCard,
  SpaceBar,
  detectMagicFromBytes,
} from "./components";
import { useFoldStore } from "./store";
import {
  ArchiveOverview,
  DropInspectionResult,
  DroppedItemInfo,
  ProgressEvent,
  RecoveryReport,
  SpaceSaverProbeResult,
  StartupRecoveryInfo,
} from "./types";

function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(1024));
  return `${(bytes / Math.pow(1024, i)).toFixed(i === 0 ? 0 : 2)} ${units[i]}`;
}

export default function App() {
  const store = useFoldStore();
  const [nativeDragOver, setNativeDragOver] = useState(false);
  const listParentRef = useRef<HTMLDivElement>(null);

  const entries = store.overview?.entries ?? [];
  const rowVirtualizer = useVirtualizer({
    count: entries.length,
    getScrollElement: () => listParentRef.current,
    estimateSize: () => 28,
    overscan: 10,
  });

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", store.theme);
  }, [store.theme]);

  useEffect(() => {
    let unlistenProgress: (() => void) | null = null;
    let unlistenJobState: (() => void) | null = null;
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
          store.setIsRunning(true);
        } else {
          store.setIsRunning(false);
          if (state === "paused") {
            if (reason) store.setStatusMessage(reason);
            invoke<StartupRecoveryInfo | null>("check_startup_recovery")
              .then((info) => {
                if (info) store.setStartupRecovery(info);
              })
              .catch(() => {});
          } else if (state === "finished") {
            store.setStartupRecovery(null);
            store.setRecoveryReport(null);
          }
        }
      })
        .then((fn) => {
          unlistenJobState = fn;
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
      invoke<StartupRecoveryInfo | null>("check_startup_recovery")
        .then((info) => {
          if (info) {
            store.setStartupRecovery(info);
          }
        })
        .catch(() => {});
    } catch {
      // Ignore outside Tauri runtime
    }

    return () => {
      unlistenProgress?.();
      unlistenJobState?.();
      unlistenDragDrop?.();
    };
  }, []);

  async function handleInspect() {
    if (!store.archivePath) return;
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
    store.setIsRunning(true);
    store.setProgress(null);
    store.resetFileStatuses();
    try {
      if (store.direction === "extract") {
        const sel =
          store.overview && store.selectedIndices.size < store.overview.entries.length
            ? Array.from(store.selectedIndices)
            : null;
        const summary = await invoke<{
          extracted_count: number;
          bytes_freed: number;
          cancelled: boolean;
        }>("run_extract", {
          archivePath: store.archivePath,
          destDir: store.destDir,
          mode: store.mode,
          selectedIndices: sel,
          enableDedup: store.enableDedup,
        });
        store.setStatusMessage(
          summary.cancelled
            ? `Cancelled. Extracted ${summary.extracted_count} files, freed ${formatBytes(summary.bytes_freed)}. Archive intact.`
            : `Extracted ${summary.extracted_count} files. Freed ${formatBytes(summary.bytes_freed)}.`
        );
      } else {
        const summary = await invoke<{
          packed_count: number;
          bytes_freed: number;
          cancelled: boolean;
        }>("run_compress", {
          sourceDir: store.sourceDir,
          archivePath: store.archivePath,
          mode: store.mode,
          useRecycleBin: store.useRecycleBin,
          compressionLevel: 6,
        });
        store.setStatusMessage(
          summary.cancelled
            ? `Cancelled. Packed ${summary.packed_count} files, freed ${formatBytes(summary.bytes_freed)}.`
            : `Packed ${summary.packed_count} files. Freed ${formatBytes(summary.bytes_freed)}.`
        );
      }
    } catch (err) {
      store.setStatusMessage(`Error: ${String(err)}`);
    } finally {
      store.setIsRunning(false);
    }
  }

  async function handleResume() {
    const rec = store.startupRecovery;
    const archivePath = rec?.archive_path || store.archivePath;
    const targetDir = rec?.target_dir || (store.direction === "extract" ? store.destDir : store.sourceDir);
    const direction = rec?.direction || store.direction;

    store.setIsRunning(true);
    store.resetFileStatuses();
    try {
      if (direction === "extract") {
        await invoke("run_resume_extract", {
          archivePath,
          destDir: targetDir,
        });
      } else {
        await invoke("run_resume_compress", {
          sourceDir: targetDir,
          archivePath,
        });
      }
      store.setStartupRecovery(null);
      store.setRecoveryReport(null);
      store.setStatusMessage("Resumed and completed.");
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
      const kept = await invoke<number>("stop_and_keep_done", { archivePath });
      store.setStartupRecovery(null);
      store.setRecoveryReport(null);
      store.setStatusMessage(
        `Stopped cleanly. Kept ${kept} verified file(s); remaining entries intact.`
      );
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
    } catch (err) {
      store.setStatusMessage(`Inspect error: ${String(err)}`);
    }
  }

  async function handleFilesSelected(files: FileList, intent?: "extract" | "compress") {
    const nativePaths = Array.from(files)
      .map((f) => (f as File & { path?: string }).path)
      .filter((p): p is string => Boolean(p));
    if (nativePaths.length > 0) {
      await handlePathsDropped(nativePaths);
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
    const compressAccepted = items.filter((i) => i.accepted && (i.kind !== "archive" || intent === "compress"));
    const compressBytes = compressAccepted.reduce((acc, i) => acc + i.size, 0);

    const suggestedDirection =
      intent ?? (firstAcceptedArchive ? "extract" : "compress");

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
  const isEmptyState =
    store.droppedItems.length === 0 &&
    !store.overview &&
    !store.compressDryRun &&
    !store.archivePath.trim() &&
    !store.sourceDir.trim();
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

  return (
    <div className="app-shell" onDragOver={(e) => e.preventDefault()} onDrop={handleDrop}>
      <header className="topbar">
        <div className="brand">
          <Archive size={16} strokeWidth={1.5} />
          <h1>Fold</h1>
          {store.overview && <Badge tone="accent">{store.overview.format}</Badge>}
        </div>
        <div className="row">
          <div className="tabs">
            <Button
              size="sm"
              variant={store.direction === "extract" ? "primary" : "default"}
              icon={<FolderOutput size={16} strokeWidth={1.5} />}
              onClick={() => store.setDirection("extract")}
            >
              Extract
            </Button>
            <Button
              size="sm"
              variant={store.direction === "compress" ? "primary" : "default"}
              icon={<Archive size={16} strokeWidth={1.5} />}
              onClick={() => store.setDirection("compress")}
            >
              Compress
            </Button>
          </div>
          <Button
            size="sm"
            variant="ghost"
            onClick={store.toggleTheme}
            aria-label="Toggle theme"
            icon={
              store.theme === "dark" ? (
                <Sun size={16} strokeWidth={1.5} />
              ) : (
                <Moon size={16} strokeWidth={1.5} />
              )
            }
          />
        </div>
      </header>

      {store.startupRecovery && (
        <ResumeCard
          recovery={store.startupRecovery}
          disabled={store.isRunning}
          onResume={() => void handleResume()}
          onStopAndKeep={() => void handleStopAndKeep()}
        />
      )}

      {isEmptyState ? (
        <DropZone
          onFilesSelected={(files, intent) => void handleFilesSelected(files, intent)}
          externalDragOver={nativeDragOver}
          disabled={store.isRunning}
        />
      ) : (
        <>
          {store.droppedItems.length > 0 && (
            <Card
              title={`Dropped Items (${store.droppedItems.length})`}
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

          {(dryRun || compressDryRun) && (
            <Card title="Dry Run Summary" compact>
              <p className="body-sm">
                {dryRun ? dryRun.preflight_summary : compressDryRun?.summary}
              </p>
              <div className="dry-run-grid">
                <div className="dry-run-cell">
                  <span className="field__label">Files</span>
                  <Mono>{String(dryRun ? dryRun.file_count : compressDryRun?.file_count ?? 0)}</Mono>
                </div>
                <div className="dry-run-cell">
                  <span className="field__label">Size</span>
                  <Mono>
                    {dryRun
                      ? `${formatBytes(dryRun.archive_bytes)} / ${formatBytes(dryRun.total_uncompressed)}`
                      : formatBytes(compressDryRun?.total_source_bytes ?? 0)}
                  </Mono>
                </div>
                <div className="dry-run-cell">
                  <span className="field__label">Peak space (Space-saver vs normal)</span>
                  <Mono>
                    {dryRun
                      ? `${formatBytes(dryRun.peak_bytes_space_saver)} vs ${formatBytes(dryRun.peak_bytes_normal)}`
                      : `${formatBytes(compressDryRun?.peak_bytes_space_saver ?? 0)} vs ${formatBytes(compressDryRun?.peak_bytes_normal ?? 0)}`}
                  </Mono>
                </div>
              </div>
            </Card>
          )}

          <Card title={store.direction === "extract" ? "Extract Archive" : "Compress Directory"}>
        <div className="field">
          <label className="field__label">Archive path</label>
          <div className="row">
            <input
              type="text"
              className="input mono"
              placeholder="D:\archives\bundle.zip"
              value={store.archivePath}
              onChange={(e) => store.setArchivePath(e.target.value)}
            />
            {store.direction === "extract" && (
              <Button onClick={handleInspect} disabled={store.isRunning}>
                Inspect
              </Button>
            )}
          </div>
        </div>

        {store.direction === "extract" ? (
          <div className="field">
            <label className="field__label">Destination directory</label>
            <input
              type="text"
              className="input mono"
              placeholder="D:\extracted"
              value={store.destDir}
              onChange={(e) => store.setDestDir(e.target.value)}
            />
          </div>
        ) : (
          <div className="field">
            <label className="field__label">Source directory</label>
            <input
              type="text"
              className="input mono"
              placeholder="D:\folder-to-pack"
              value={store.sourceDir}
              onChange={(e) => store.setSourceDir(e.target.value)}
              onBlur={(e) => void handleProbePath(e.target.value)}
            />
          </div>
        )}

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

        <div className="options-row">
          {store.direction === "compress" && (
            <label className="checkbox">
              <input
                type="checkbox"
                checked={store.useRecycleBin}
                onChange={(e) => store.setUseRecycleBin(e.target.checked)}
              />
              <span>Move originals to Recycle Bin before final delete</span>
            </label>
          )}
          {store.direction === "extract" && (
            <label className="checkbox">
              <input
                type="checkbox"
                checked={store.enableDedup}
                onChange={(e) => store.setEnableDedup(e.target.checked)}
              />
              <span>Deduplicate identical files via hard-link</span>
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
                    ? String(dryRun.file_count)
                    : store.overview
                      ? String(entries.length)
                      : "Run Inspect first"}
                </Mono>
              </li>
              <li>
                <span className="destructive-summary__key">Size</span>
                <Mono>
                  {dryRun
                    ? `${formatBytes(dryRun.archive_bytes)} archive / ${formatBytes(dryRun.total_uncompressed)} uncompressed`
                    : "Run Inspect first"}
                </Mono>
              </li>
              <li>
                <span className="destructive-summary__key">Peak space</span>
                <Mono>
                  {dryRun
                    ? store.mode === "SpaceSaver"
                      ? `${formatBytes(dryRun.peak_bytes_space_saver)} (vs ${formatBytes(dryRun.peak_bytes_normal)} normal)`
                      : formatBytes(dryRun.peak_bytes_normal)
                    : "Run Inspect first"}
                </Mono>
              </li>
            </ul>
          </div>
        )}

        <div className="actions-row">
          {store.mode === "Safe" ? (
            <Button
              variant="primary"
              onClick={() => void executeJob()}
              disabled={store.isRunning}
              icon={<Play size={16} strokeWidth={1.5} />}
            >
              {store.direction === "extract" ? "Extract" : "Compress"}
            </Button>
          ) : (
            <HoldToConfirmButton
              label={`Hold to ${store.direction === "extract" ? "Extract" : "Compress"} (${
                store.mode === "SpaceSaver" ? "Space-saver" : "Move-on-finish"
              })`}
              disabled={store.isRunning}
              onConfirm={() => void executeJob()}
            />
          )}
          {store.isRunning && (
            <>
              <Button
                onClick={() => void handlePause()}
                icon={<Pause size={16} strokeWidth={1.5} />}
              >
                Pause
              </Button>
              <Button
                variant="destructive"
                onClick={handleCancel}
                icon={<X size={16} strokeWidth={1.5} />}
              >
                Cancel
              </Button>
            </>
          )}
        </div>
      </Card>

      <Card
        title="Disk & Progress"
        compact
        headerRight={
          <Mono>
            {`Freed ${formatBytes(store.progress?.bytes_freed ?? 0)}`}
          </Mono>
        }
      >
        <SpaceBar
          progress={store.progress}
          totalJobBytes={store.overview?.dry_run?.archive_bytes ?? 0}
          direction={store.direction}
        />
        <ProgressBar
          value={pct}
          tone={store.mode === "SpaceSaver" ? "safe" : "accent"}
          label={
            store.progress
              ? `${store.progress.done} / ${store.progress.total} files (${pct}%)`
              : "Idle"
          }
          readout={
            store.progress
              ? `${formatBytes(store.progress.bytes_left)} remaining`
              : store.statusMessage
          }
        />
      </Card>

      {entries.length > 0 && (
        <Card
          title={`Archive Entries (${entries.length})`}
          compact
          headerRight={<Mono muted>{`${store.selectedIndices.size} selected`}</Mono>}
        >
          <div ref={listParentRef} className="virtual-list">
            <div
              style={{
                height: `${rowVirtualizer.getTotalSize()}px`,
                width: "100%",
                position: "relative",
              }}
            >
              {rowVirtualizer.getVirtualItems().map((virtualRow) => {
                const entry = entries[virtualRow.index];
                const rowState = store.fileStatuses[entry.index] ?? { status: "waiting" as const };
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
                    <label className="entry-label">
                      <FileStatusGlyph status={rowState.status} />
                      <input
                        type="checkbox"
                        checked={store.selectedIndices.has(entry.index)}
                        onChange={() => store.toggleEntry(entry.index)}
                      />
                      <Mono truncate className="entry-name">
                        {entry.name}
                      </Mono>
                    </label>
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
      )}
        </>
      )}

      <footer className="app-footer">
        <Mono muted>{store.statusMessage}</Mono>
        <JournalIndicator lastRecord={store.journalSeq} pulseKey={store.journalPulseKey} />
      </footer>
    </div>
  );
}
