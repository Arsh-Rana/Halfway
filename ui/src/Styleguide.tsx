import { useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertTriangle,
  Archive,
  Check,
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
import {
  DroppedItemInfo,
  FileRowState,
  FileStatus,
  OperationMode,
  ProgressEvent,
  SpaceSaverProbeResult,
  StartupRecoveryInfo,
} from "./types";
import { useFoldStore } from "./store";

const NEUTRAL_TOKENS = [
  { name: "--bg-canvas", label: "Canvas" },
  { name: "--bg-surface", label: "Surface" },
  { name: "--bg-elevated", label: "Elevated" },
  { name: "--bg-subtle", label: "Subtle" },
  { name: "--border-default", label: "Border" },
  { name: "--border-strong", label: "Border Strong" },
  { name: "--text-primary", label: "Text Primary" },
  { name: "--text-secondary", label: "Text Secondary" },
  { name: "--text-muted", label: "Text Muted" },
];

const SEMANTIC_TOKENS = [
  { name: "--accent", label: "Accent (Cobalt)" },
  { name: "--safe", label: "Safe (Green)" },
  { name: "--caution", label: "Caution (Amber)" },
  { name: "--destructive", label: "Destructive (Red)" },
];

const SPACING_TOKENS = [4, 8, 12, 16, 24];
const GB = 1024 * 1024 * 1024;

const MOCK_SPACE_STREAM: Array<ProgressEvent | null> = [
  null,
  {
    done: 1,
    total: 12,
    bytes_freed: Math.round(0.9 * GB),
    bytes_left: Math.round(9.1 * GB),
    bytes_processed: Math.round(0.9 * GB),
    peak_extra_bytes: Math.round(0.25 * GB),
    current_file: "assets/pack-01.pak",
  },
  {
    done: 4,
    total: 12,
    bytes_freed: Math.round(3.1 * GB),
    bytes_left: Math.round(6.9 * GB),
    bytes_processed: Math.round(3.1 * GB),
    peak_extra_bytes: Math.round(0.4 * GB),
    current_file: "assets/textures-hd.bin",
  },
  {
    done: 8,
    total: 12,
    bytes_freed: Math.round(6.8 * GB),
    bytes_left: Math.round(3.2 * GB),
    bytes_processed: Math.round(6.8 * GB),
    peak_extra_bytes: Math.round(0.4 * GB),
    current_file: "audio/dialogue.ogg",
  },
  {
    done: 12,
    total: 12,
    bytes_freed: 10 * GB,
    bytes_left: 0,
    bytes_processed: 10 * GB,
    peak_extra_bytes: Math.round(0.4 * GB),
    current_file: "assets/final-manifest.json",
  },
];

const MOCK_FILES = [
  { index: 0, name: "assets/pack-01.pak", size: "412.40 MB" },
  { index: 1, name: "assets/textures-hd.bin", size: "1.24 GB" },
  { index: 2, name: "audio/dialogue.ogg", size: "284.10 MB" },
  { index: 3, name: "bin/fold-core.dll", size: "18.60 MB" },
  { index: 4, name: "shaders/pbr-cache.spv", size: "96.05 MB" },
  { index: 5, name: "assets/final-manifest.json", size: "412 KB" },
];

const INITIAL_ROW_STATES: Record<number, FileRowState> = {
  0: { status: "done" },
  1: { status: "verifying" },
  2: { status: "decoding" },
  3: { status: "waiting" },
  4: { status: "failed", reason: "CRC32 mismatch, expected CBF43926" },
  5: { status: "waiting" },
};

const STATUS_CYCLE: FileStatus[] = ["waiting", "decoding", "verifying", "done"];

export default function Styleguide() {
  const { theme, toggleTheme } = useFoldStore();
  const [samplePct, setSamplePct] = useState(64);
  const [streamIndex, setStreamIndex] = useState(2);
  const [rowStates, setRowStates] = useState<Record<number, FileRowState>>(INITIAL_ROW_STATES);
  const [sgJournalSeq, setSgJournalSeq] = useState<number>(14);
  const [sgPulseKey, setSgPulseKey] = useState<number>(0);
  const [holdCount, setHoldCount] = useState<number>(0);
  const [previewReduced, setPreviewReduced] = useState<boolean>(false);
  const [sgMode, setSgMode] = useState<OperationMode>("Safe");
  const [simulateCow, setSimulateCow] = useState<boolean>(false);
  const [sgDropped, setSgDropped] = useState<DroppedItemInfo[]>([]);
  const [resumeSlideKey, setResumeSlideKey] = useState<number>(1);
  const [resumeActionMsg, setResumeActionMsg] = useState<string>("Idle");
  const sgListRef = useRef<HTMLDivElement>(null);

  const mockStartupRecovery: StartupRecoveryInfo = {
    archive_path: "D:\\archives\\dataset-2026.zip",
    archive_name: "dataset-2026.zip",
    target_dir: "D:\\extracted\\dataset-2026",
    journal_path: "D:\\archives\\dataset-2026.fold-journal",
    direction: "extract",
    completed_count: 812,
    remaining_count: 392,
    bytes_freed: Math.round(2.4 * 1024 * 1024 * 1024),
    last_record_epoch_ms: Date.UTC(2026, 10, 28, 16, 45, 12),
    last_record_seq: 814,
    report: {
      state: { InProgress: { direction: "extract", completed: 812, total: 1204 } },
      direction: "extract",
      completed_items: ["assets/pack-01.pak", "assets/textures-hd.bin"],
      remaining_items: ["audio/dialogue.ogg", "bin/fold-core.dll"],
      bytes_preserved: Math.round(6.1 * 1024 * 1024 * 1024),
      plain_language_summary:
        "Interrupted extract: 812 of 1,204 file(s) (6.10 GB) are safely extracted on disk. 392 remaining file(s) are still intact inside the archive.",
    },
  };

  async function handleStyleguideDrop(files: FileList) {
    const next: DroppedItemInfo[] = [];
    for (const f of Array.from(files)) {
      const head = new Uint8Array(await f.slice(0, 32).arrayBuffer());
      const magic = detectMagicFromBytes(head, f.name, f.size);
      next.push({
        path: f.name,
        name: f.name,
        kind: magic.isArchive ? "archive" : "file",
        detected_type: magic.type,
        size: f.size,
        accepted: magic.isArchive ? magic.canExtract : magic.rejectionReason === null,
        rejection_reason: magic.rejectionReason,
      });
    }
    setSgDropped(next);
  }

  function simulateSampleDrop() {
    const zipBytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 0x14, 0x00]);
    const uhaBytes = new Uint8Array([0x55, 0x48, 0x41, 0x04, 0x00]);
    const zipMagic = detectMagicFromBytes(zipBytes, "dataset-v2.dat", 6_900_000_000);
    const uhaMagic = detectMagicFromBytes(uhaBytes, "legacy-pack.uha", 42_000_000);
    setSgDropped([
      {
        path: "dataset-v2.dat",
        name: "dataset-v2.dat",
        kind: "archive",
        detected_type: zipMagic.type,
        size: 6_900_000_000,
        accepted: zipMagic.canExtract,
        rejection_reason: zipMagic.rejectionReason,
      },
      {
        path: "legacy-pack.uha",
        name: "legacy-pack.uha",
        kind: "archive",
        detected_type: uhaMagic.type,
        size: 42_000_000,
        accepted: uhaMagic.canExtract,
        rejection_reason: uhaMagic.rejectionReason,
      },
    ]);
  }

  const mockProbe: SpaceSaverProbeResult | null = simulateCow
    ? {
        supported: false,
        free_before: 10_000_000_000,
        free_after_write: 9_996_000_000,
        free_after_truncate: 9_996_000_000,
        bytes_reclaimed: 0,
        reason: "Volume does not free space on truncate (copy-on-write)",
      }
    : null;

  const sgVirtualizer = useVirtualizer({
    count: MOCK_FILES.length,
    getScrollElement: () => sgListRef.current,
    estimateSize: () => 28,
    overscan: 4,
  });

  function stepRowOne() {
    setRowStates((prev) => {
      const cur = prev[1]?.status ?? "waiting";
      const next = STATUS_CYCLE[(STATUS_CYCLE.indexOf(cur) + 1) % STATUS_CYCLE.length];
      return { ...prev, 1: { status: next } };
    });
  }

  function triggerJournalSync() {
    setSgJournalSeq((n) => n + 1);
    setSgPulseKey((k) => k + 1);
  }

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <Archive size={16} strokeWidth={1.5} />
          <h1>Fold Design System</h1>
          <Badge tone="neutral">/styleguide</Badge>
        </div>
        <div className="row">
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              window.location.hash = "";
              if (window.location.pathname === "/styleguide") {
                window.location.pathname = "/";
              }
            }}
          >
            Back to app
          </Button>
          <Button
            size="sm"
            onClick={toggleTheme}
            icon={theme === "dark" ? <Sun size={16} strokeWidth={1.5} /> : <Moon size={16} strokeWidth={1.5} />}
          >
            {theme === "dark" ? "Light" : "Dark"}
          </Button>
        </div>
      </header>

      <Card title="Color Tokens" headerRight={<Mono muted>Warm gray + 1 accent + 3 semantic</Mono>}>
        <div className="sg-grid">
          {NEUTRAL_TOKENS.map((t) => (
            <div key={t.name} className="sg-swatch">
              <span className="sg-swatch__chip" style={{ backgroundColor: `var(${t.name})` }} />
              <div className="sg-swatch__info">
                <span>{t.label}</span>
                <Mono muted>{t.name}</Mono>
              </div>
            </div>
          ))}
        </div>
        <div className="sg-grid">
          {SEMANTIC_TOKENS.map((t) => (
            <div key={t.name} className="sg-swatch">
              <span className="sg-swatch__chip" style={{ backgroundColor: `var(${t.name})` }} />
              <div className="sg-swatch__info">
                <span>{t.label}</span>
                <Mono muted>{t.name}</Mono>
              </div>
            </div>
          ))}
        </div>
      </Card>

      <Card title="Typography & Spacing Scale" headerRight={<Mono muted>12 / 13 / 14 / 16 / 20 px</Mono>}>
        <div className="sg-type-list">
          <div className="sg-type-row">
            <Mono muted>20px</Mono>
            <span style={{ fontSize: "var(--text-xl)", fontWeight: 600 }}>
              ubuntu-24.04-desktop.zip
            </span>
          </div>
          <div className="sg-type-row">
            <Mono muted>16px</Mono>
            <span style={{ fontSize: "var(--text-lg)", fontWeight: 600 }}>
              142 entries verified, 2.40 GB freed
            </span>
          </div>
          <div className="sg-type-row">
            <Mono muted>14px</Mono>
            <span style={{ fontSize: "var(--text-md)" }}>
              Truncates archive after fsync and atomic rename.
            </span>
          </div>
          <div className="sg-type-row">
            <Mono muted>13px</Mono>
            <span style={{ fontSize: "var(--text-sm)", color: "var(--text-secondary)" }}>
              SHA-256 and CRC32 verified against central directory metadata.
            </span>
          </div>
          <div className="sg-type-row">
            <Mono muted>12px</Mono>
            <Mono>D:\archives\dataset.fold | CRC32 0xCBF43926 | 64.01 MB</Mono>
          </div>
        </div>

        <div className="sg-spacing-list">
          {SPACING_TOKENS.map((px) => (
            <div key={px} className="sg-spacing-item">
              <Mono muted>{px}px</Mono>
              <span className="sg-spacing-bar" style={{ width: `${px * 4}px` }} />
            </div>
          ))}
        </div>
      </Card>

      <Card title="Button Variants" headerRight={<Mono muted>1px border, 4px radius, 120ms</Mono>}>
        <div className="row wrap">
          <Button icon={<FolderOutput size={16} strokeWidth={1.5} />}>Default</Button>
          <Button variant="primary" icon={<Play size={16} strokeWidth={1.5} />}>
            Start Extract
          </Button>
          <Button variant="safe" icon={<Shield size={16} strokeWidth={1.5} />}>
            Safe Mode
          </Button>
          <Button variant="caution" icon={<AlertTriangle size={16} strokeWidth={1.5} />}>
            Move on Finish
          </Button>
          <Button variant="destructive" icon={<X size={16} strokeWidth={1.5} />}>
            Space-saver
          </Button>
          <Button variant="ghost">Cancel</Button>
          <Button size="sm" icon={<RotateCcw size={16} strokeWidth={1.5} />}>
            Resume
          </Button>
        </div>
      </Card>

      <Card title="Badge & Mono">
        <div className="row wrap">
          <Badge tone="neutral">ZIP64</Badge>
          <Badge tone="accent" icon={<Archive size={16} strokeWidth={1.5} />}>
            .fold
          </Badge>
          <Badge tone="safe" icon={<Check size={16} strokeWidth={1.5} />}>
            Verified
          </Badge>
          <Badge tone="caution" icon={<AlertTriangle size={16} strokeWidth={1.5} />}>
            CoW Fallback
          </Badge>
          <Badge tone="destructive">Destructive</Badge>
        </div>
        <Mono block>
          ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
        </Mono>
      </Card>

      <Card
        title="SpaceBar (Mock Event Stream)"
        headerRight={
          <div className="row">
            <Mono muted>{`Event ${streamIndex}/${MOCK_SPACE_STREAM.length - 1}`}</Mono>
            <Button
              size="sm"
              disabled={streamIndex === 0}
              onClick={() => setStreamIndex((i) => Math.max(0, i - 1))}
            >
              Prev
            </Button>
            <Button
              size="sm"
              onClick={() =>
                setStreamIndex((i) => (i + 1) % MOCK_SPACE_STREAM.length)
              }
            >
              Next Event
            </Button>
            <Button size="sm" onClick={() => setStreamIndex(0)}>
              Reset
            </Button>
          </div>
        }
      >
        <SpaceBar
          progress={MOCK_SPACE_STREAM[streamIndex]}
          totalJobBytes={10 * GB}
          direction="extract"
        />
        <Mono muted>
          {MOCK_SPACE_STREAM[streamIndex]?.current_file ?? "Preflight ready (10.00 GB archive)"}
        </Mono>
      </Card>

      <Card
        title="ProgressBar"
        headerRight={
          <div className="row">
            <Button size="sm" onClick={() => setSamplePct((p) => (p >= 100 ? 0 : p + 18))}>
              Step +18%
            </Button>
          </div>
        }
      >
        <ProgressBar
          value={samplePct}
          tone="safe"
          label={`${Math.round((samplePct / 100) * 8)} / 8 files`}
          readout={`Freed ${((samplePct / 100) * 2.4).toFixed(2)} GB`}
        />
        <ProgressBar
          value={35}
          tone="caution"
          label="Lag window: 2 entries held"
          readout="35% | 1.82 GB remaining"
        />
      </Card>

      <Card
        title="File Status Rows & Journal Footer (28px)"
        headerRight={
          <div className="row">
            <Button size="sm" onClick={stepRowOne}>
              Step Row #2
            </Button>
            <Button size="sm" onClick={triggerJournalSync}>
              Fsync Journal
            </Button>
            <Button size="sm" onClick={() => setRowStates(INITIAL_ROW_STATES)}>
              Reset
            </Button>
          </div>
        }
      >
        <div ref={sgListRef} className="virtual-list" style={{ height: "170px" }}>
          <div style={{ height: `${sgVirtualizer.getTotalSize()}px`, position: "relative" }}>
            {sgVirtualizer.getVirtualItems().map((virtualRow) => {
              const item = MOCK_FILES[virtualRow.index];
              const st = rowStates[item.index] ?? { status: "waiting" as const };
              return (
                <div
                  key={item.index}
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
                    <FileStatusGlyph status={st.status} />
                    <input type="checkbox" defaultChecked />
                    <Mono truncate className="entry-name">
                      {item.name}
                    </Mono>
                  </label>
                  {st.status === "failed" && st.reason ? (
                    <span className="entry-reason fold-mono fold-mono--truncate" title={st.reason}>
                      {st.reason}
                    </span>
                  ) : (
                    <Mono muted className="entry-stage">
                      {st.status}
                    </Mono>
                  )}
                  <Mono muted className="entry-size">
                    {item.size}
                  </Mono>
                </div>
              );
            })}
          </div>
        </div>
        <footer className="app-footer">
          <Mono muted>Hover "Journal" dot to inspect last fsynced sequence</Mono>
          <JournalIndicator lastRecord={sgJournalSeq} pulseKey={sgPulseKey} />
        </footer>
      </Card>

      <Card
        title="ResumeCard (Startup Recovery)"
        headerRight={
          <div className="row">
            <Mono muted>{resumeActionMsg}</Mono>
            <Button size="sm" onClick={() => setResumeSlideKey((k) => k + 1)}>
              Replay Slide-in
            </Button>
          </div>
        }
      >
        <ResumeCard
          key={resumeSlideKey}
          recovery={mockStartupRecovery}
          onResume={() => setResumeActionMsg("Resume triggered")}
          onStopAndKeep={() => setResumeActionMsg("Stopped & kept 812 files")}
        />
      </Card>

      <Card
        title="DropZone (Empty State & Magic Byte Detection)"
        headerRight={
          <div className="row">
            <Button size="sm" onClick={simulateSampleDrop}>
              Simulate Drop
            </Button>
            {sgDropped.length > 0 && (
              <Button size="sm" variant="ghost" onClick={() => setSgDropped([])}>
                Clear
              </Button>
            )}
          </div>
        }
      >
        <DropZone onFilesSelected={(files) => void handleStyleguideDrop(files)} />
        {sgDropped.length > 0 && (
          <div className="dropped-list">
            {sgDropped.map((item) => (
              <div key={item.name} className="dropped-row">
                <Mono truncate className="dropped-row__name">
                  {item.name}
                </Mono>
                <Mono muted className="dropped-row__type">
                  {item.detected_type}
                </Mono>
                {!item.accepted && item.rejection_reason && (
                  <span className="dropped-row__reason fold-mono fold-mono--truncate">
                    {item.rejection_reason}
                  </span>
                )}
                <Mono muted className="dropped-row__size">
                  {`${(item.size / 1_000_000).toFixed(1)} MB`}
                </Mono>
              </div>
            ))}
          </div>
        )}
      </Card>

      <Card
        title="ModeSegmentedControl (radiogroup)"
        headerRight={
          <Button size="sm" onClick={() => setSimulateCow((v) => !v)}>
            {simulateCow ? "Probe: Unsupported (CoW)" : "Probe: Supported"}
          </Button>
        }
      >
        <ModeSegmentedControl
          value={sgMode}
          onChange={setSgMode}
          direction="extract"
          spaceSaverProbe={mockProbe}
        />
      </Card>

      <Card
        title="HoldToConfirmButton (Destructive Action)"
        headerRight={
          <div className="row">
            <Mono muted>{`Confirmed ${holdCount}x`}</Mono>
            <Button size="sm" onClick={() => setPreviewReduced((v) => !v)}>
              {previewReduced ? "Mode: Reduced motion (2-step)" : "Mode: 1.2s Hold"}
            </Button>
          </div>
        }
      >
        <div className="destructive-summary">
          <p className="destructive-summary__sentence">
            The archive will be shortened as files are verified. This cannot be undone.
          </p>
          <ul className="destructive-summary__list">
            <li>
              <span className="destructive-summary__key">Files</span>
              <Mono>12</Mono>
            </li>
            <li>
              <span className="destructive-summary__key">Size</span>
              <Mono>6.90 GB archive / 10.00 GB uncompressed</Mono>
            </li>
            <li>
              <span className="destructive-summary__key">Peak space</span>
              <Mono>0.40 GB (vs 16.90 GB normal)</Mono>
            </li>
          </ul>
        </div>
        <div className="row">
          <HoldToConfirmButton
            label="Hold to Extract (Space-saver)"
            forceReducedMotion={previewReduced}
            onConfirm={() => setHoldCount((c) => c + 1)}
          />
          <Mono muted>Hold pointer or press and hold Space / Enter for 1.2s</Mono>
        </div>
      </Card>

      <div className="sg-two-col">
        <Card title="Safe Notice" tone="safe" compact>
          <span className="body-sm">Archive unmodified. 4.12 GB verified.</span>
        </Card>
        <Card title="Destructive Notice" tone="destructive" compact>
          <span className="body-sm">Source files deleted after read-back check.</span>
        </Card>
      </div>
    </div>
  );
}
