import { useEffect, useState } from "react";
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
import { Badge, Button, Card, Mono, ProgressBar, SpaceBar } from "./components";
import { ProgressEvent } from "./types";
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

export default function Styleguide() {
  const { theme, toggleTheme } = useFoldStore();
  const [samplePct, setSamplePct] = useState(64);
  const [streamIndex, setStreamIndex] = useState(2);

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
