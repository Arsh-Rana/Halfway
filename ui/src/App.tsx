import React, { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Archive,
  AlertTriangle,
  CheckCircle2,
  FolderOutput,
  HardDrive,
  Moon,
  Play,
  RotateCcw,
  Shield,
  Sun,
  XOctagon,
} from "lucide-react";
import { useFoldStore } from "./store";
import { ArchiveOverview, OperationMode, ProgressEvent, RecoveryState } from "./types";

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
    estimateSize: () => 36,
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
      const rec = await invoke<RecoveryState>("check_recovery", {
        archivePath: store.archivePath,
      });
      store.setRecoveryState(rec);
      store.setStatusMessage(
        overview.dry_run
          ? `${overview.dry_run.preflight_summary} (${overview.format}, ${overview.entries.length} entries)`
          : `Detected ${overview.format} (${overview.entries.length} entries) — ${overview.capabilities.notes}`
      );
    } catch (err) {
      store.setStatusMessage(`Inspect error: ${String(err)}`);
    }
  }

  function requestRun() {
    if (store.mode === "Safe") {
      void executeJob();
    } else {
      store.setShowDestructiveConfirm(true);
    }
  }

  async function executeJob() {
    store.setShowDestructiveConfirm(false);
    store.setIsRunning(true);
    store.setProgress(null);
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
            ? `Cancelled safely: extracted ${summary.extracted_count} files, freed ${formatBytes(summary.bytes_freed)}. Remaining archive is valid.`
            : `Extracted ${summary.extracted_count} files and freed ${formatBytes(summary.bytes_freed)}.`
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
            ? `Cancelled safely: packed ${summary.packed_count} files, freed ${formatBytes(summary.bytes_freed)}.`
            : `Compressed ${summary.packed_count} files and freed ${formatBytes(summary.bytes_freed)}.`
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
      store.setRecoveryState("Finished");
      store.setStatusMessage("Recovery resumed and completed safely.");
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

  const pct =
    store.progress && store.progress.total > 0
      ? Math.round((store.progress.done / store.progress.total) * 100)
      : 0;

  return (
    <div className="app-shell" onDragOver={(e) => e.preventDefault()} onDrop={handleDrop}>
      <header className="topbar">
        <div className="brand">
          <Archive size={22} />
          <h1>Fold</h1>
          <span className="subtitle">Zero-double-disk archiver</span>
        </div>
        <button className="icon-btn" onClick={store.toggleTheme} aria-label="Toggle theme">
          {store.theme === "dark" ? <Sun size={18} /> : <Moon size={18} />}
        </button>
      </header>

      <div className="tabs">
        <button
          className={store.direction === "extract" ? "tab active" : "tab"}
          onClick={() => store.setDirection("extract")}
        >
          <FolderOutput size={16} /> Extract
        </button>
        <button
          className={store.direction === "compress" ? "tab active" : "tab"}
          onClick={() => store.setDirection("compress")}
        >
          <Archive size={16} /> Compress
        </button>
      </div>

      {typeof store.recoveryState === "object" && "InProgress" in store.recoveryState && (
        <div className="recovery-card">
          <RotateCcw size={20} />
          <div className="recovery-body">
            <strong>Interrupted {store.recoveryState.InProgress.direction} job found</strong>
            <span>
              {store.recoveryState.InProgress.completed} / {store.recoveryState.InProgress.total}{" "}
              entries completed before crash.
            </span>
          </div>
          <button className="btn primary" onClick={handleResume} disabled={store.isRunning}>
            Resume Safely
          </button>
        </div>
      )}

      <section className="card inputs-card">
        <div className="field">
          <label>Archive Path (.zip, .tar.gz, .7z, .rar, ...)</label>
          <div className="row">
            <input
              type="text"
              placeholder="D:\archives\bundle.zip"
              value={store.archivePath}
              onChange={(e) => store.setArchivePath(e.target.value)}
            />
            {store.direction === "extract" && (
              <button className="btn" onClick={handleInspect} disabled={store.isRunning}>
                Inspect
              </button>
            )}
          </div>
        </div>

        {store.direction === "extract" ? (
          <div className="field">
            <label>Destination Folder</label>
            <input
              type="text"
              placeholder="D:\extracted"
              value={store.destDir}
              onChange={(e) => store.setDestDir(e.target.value)}
            />
          </div>
        ) : (
          <div className="field">
            <label>Source Folder</label>
            <input
              type="text"
              placeholder="D:\folder-to-pack"
              value={store.sourceDir}
              onChange={(e) => store.setSourceDir(e.target.value)}
            />
          </div>
        )}

        <div className="mode-row">
          <span className="label">Safety Mode:</span>
          {(["Safe", "SpaceSaver", "MoveOnFinish"] as OperationMode[]).map((m) => (
            <button
              key={m}
              className={`mode-pill ${store.mode === m ? "selected" : ""} ${
                m !== "Safe" ? "destructive" : ""
              }`}
              onClick={() => store.setMode(m)}
            >
              {m === "Safe" && <Shield size={14} />}
              {m !== "Safe" && <AlertTriangle size={14} />}
              {m === "SpaceSaver" ? "Space-saver" : m === "MoveOnFinish" ? "Move-on-finish" : "Safe"}
            </button>
          ))}
        </div>

        <div className="options-row">
          {store.direction === "compress" && (
            <label className="checkbox">
              <input
                type="checkbox"
                checked={store.useRecycleBin}
                onChange={(e) => store.setUseRecycleBin(e.target.checked)}
              />
              Move originals to Recycle Bin instead of permanent delete
            </label>
          )}
          {store.direction === "extract" && (
            <label className="checkbox">
              <input
                type="checkbox"
                checked={store.enableDedup}
                onChange={(e) => store.setEnableDedup(e.target.checked)}
              />
              Deduplicate identical files via hard-link
            </label>
          )}
        </div>

        <div className="actions-row">
          <button className="btn primary" onClick={requestRun} disabled={store.isRunning}>
            <Play size={16} /> {store.direction === "extract" ? "Start Extract" : "Start Compress"}
          </button>
          {store.isRunning && (
            <button className="btn danger" onClick={handleCancel}>
              <XOctagon size={16} /> Cancel
            </button>
          )}
        </div>
      </section>

      <section className="card meter-card">
        <div className="meter-header">
          <div className="meter-title">
            <HardDrive size={18} />
            <span>Live Space-Freed Meter</span>
          </div>
          <strong>{formatBytes(store.progress?.bytes_freed ?? 0)} freed</strong>
        </div>
        <div className="progress-track">
          <div className="progress-fill" style={{ width: `${pct}%` }} />
        </div>
        <div className="meter-meta">
          <span>
            {store.progress ? `${store.progress.done} / ${store.progress.total} files (${pct}%)` : "Idle"}
          </span>
          <span>
            {store.progress
              ? `${formatBytes(store.progress.bytes_remaining)} remaining`
              : store.statusMessage}
          </span>
        </div>
      </section>

      {entries.length > 0 && (
        <section className="card browser-card">
          <div className="browser-header">
            <strong>Archive Browser ({entries.length} entries)</strong>
            <span>{store.selectedIndices.size} selected</span>
          </div>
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
                      <input
                        type="checkbox"
                        checked={store.selectedIndices.has(entry.index)}
                        onChange={() => store.toggleEntry(entry.index)}
                      />
                      <span className="entry-name">{entry.name}</span>
                    </label>
                    <span className="entry-size">{formatBytes(entry.uncompressed_size)}</span>
                  </div>
                );
              })}
            </div>
          </div>
        </section>
      )}

      {store.showDestructiveConfirm && (
        <div className="modal-backdrop">
          <div className="modal danger-modal">
            <div className="modal-title">
              <AlertTriangle size={22} color="#ef4444" />
              <h3>Confirm Destructive Mode ({store.mode})</h3>
            </div>
            <p>
              {store.direction === "extract"
                ? "Space-saver mode shrinks and truncates the archive in-place as files are verified and written. This cannot be undone."
                : "Original source files will be removed after each file is verified inside the archive."}
            </p>
            <div className="modal-actions">
              <button className="btn" onClick={() => store.setShowDestructiveConfirm(false)}>
                Cancel
              </button>
              <button className="btn danger" onClick={executeJob}>
                <CheckCircle2 size={16} /> Confirm & Run
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
