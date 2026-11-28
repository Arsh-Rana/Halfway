import React, { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertTriangle,
  Archive,
  FolderOutput,
  Moon,
  Play,
  RotateCcw,
  Shield,
  Sun,
  X,
} from "lucide-react";
import {
  Badge,
  Button,
  Card,
  FileStatusGlyph,
  HoldToConfirmButton,
  JournalIndicator,
  Mono,
  ProgressBar,
  SpaceBar,
} from "./components";
import { useFoldStore } from "./store";
import { ArchiveOverview, OperationMode, ProgressEvent, RecoveryReport } from "./types";

function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(1024));
  return `${(bytes / Math.pow(1024, i)).toFixed(i === 0 ? 0 : 2)} ${units[i]}`;
}

export default function App() {
  const store = useFoldStore();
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
    const unlistenPromise = listen<ProgressEvent>("fold://progress", (event) => {
      store.setProgress(event.payload);
    });
    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  async function handleInspect() {
    if (!store.archivePath) return;
    try {
      const overview = await invoke<ArchiveOverview>("inspect_archive", {
        archivePath: store.archivePath,
      });
      store.setOverview(overview);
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
    store.setIsRunning(true);
    store.resetFileStatuses();
    try {
      if (store.direction === "extract") {
        await invoke("run_resume_extract", {
          archivePath: store.archivePath,
          destDir: store.destDir,
        });
      } else {
        await invoke("run_resume_compress", {
          sourceDir: store.sourceDir,
          archivePath: store.archivePath,
        });
      }
      store.setRecoveryReport(null);
      store.setStatusMessage("Resumed and completed.");
    } catch (err) {
      store.setStatusMessage(`Resume failed: ${String(err)}`);
    } finally {
      store.setIsRunning(false);
    }
  }

  async function handleCancel() {
    await invoke("cancel_current_job");
  }

  function handleDrop(e: React.DragEvent<HTMLDivElement>) {
    e.preventDefault();
    const file = e.dataTransfer.files?.[0];
    if (file) {
      const anyFile = file as File & { path?: string };
      if (anyFile.path) {
        store.setArchivePath(anyFile.path);
      }
    }
  }

  const dryRun = store.overview?.dry_run ?? null;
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

      {store.recoveryReport &&
        typeof store.recoveryReport.state === "object" &&
        "InProgress" in store.recoveryReport.state && (
          <Card
            tone="caution"
            compact
            title={`Interrupted ${store.recoveryReport.direction} job`}
            headerRight={
              <Button
                size="sm"
                variant="caution"
                onClick={handleResume}
                disabled={store.isRunning}
                icon={<RotateCcw size={16} strokeWidth={1.5} />}
              >
                Resume
              </Button>
            }
          >
            <span className="body-sm">{store.recoveryReport.plain_language_summary}</span>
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
            />
          </div>
        )}

        <div className="mode-row">
          <span className="field__label">Mode</span>
          {(["Safe", "SpaceSaver", "MoveOnFinish"] as OperationMode[]).map((m) => {
            const active = store.mode === m;
            const variant = !active
              ? "default"
              : m === "Safe"
                ? "safe"
                : m === "MoveOnFinish"
                  ? "caution"
                  : "destructive";
            const icon =
              m === "Safe" ? (
                <Shield size={16} strokeWidth={1.5} />
              ) : (
                <AlertTriangle size={16} strokeWidth={1.5} />
              );
            const label =
              m === "SpaceSaver" ? "Space-saver" : m === "MoveOnFinish" ? "Move-on-finish" : "Safe";
            return (
              <Button key={m} size="sm" variant={variant} icon={icon} onClick={() => store.setMode(m)}>
                {label}
              </Button>
            );
          })}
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
            <Button
              variant="destructive"
              onClick={handleCancel}
              icon={<X size={16} strokeWidth={1.5} />}
            >
              Cancel
            </Button>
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

      <footer className="app-footer">
        <Mono muted>{store.statusMessage}</Mono>
        <JournalIndicator lastRecord={store.journalSeq} pulseKey={store.journalPulseKey} />
      </footer>
    </div>
  );
}
