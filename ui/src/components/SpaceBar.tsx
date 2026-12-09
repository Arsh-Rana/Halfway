import { STRINGS } from "../strings";
import { Mono } from "./Mono";
import { ProgressEvent } from "../types";

export interface SpaceBarProps {
  progress: ProgressEvent | null;
  totalJobBytes?: number;
  direction?: "extract" | "compress";
  className?: string;
}

export function formatSpaceBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(1024));
  return `${(bytes / Math.pow(1024, i)).toFixed(i === 0 ? 0 : 2)} ${units[i]}`;
}

export function SpaceBar({
  progress,
  totalJobBytes = 0,
  direction = "extract",
  className = "",
}: SpaceBarProps) {
  const bytesFreed = progress?.bytes_freed ?? 0;
  const bytesLeft = progress ? progress.bytes_left : totalJobBytes;
  const bytesExtracted = progress
    ? progress.bytes_processed
    : 0;
  const peakExtra = progress?.peak_extra_bytes ?? 0;

  // Keep extracted + remaining visually constant across 1x (50% of 2x track)
  const totalSpan = Math.max(1, bytesFreed + bytesLeft);
  const remainingFrac = progress
    ? Math.min(1, Math.max(0, bytesLeft / totalSpan))
    : totalJobBytes > 0
      ? 1
      : 0;
  const extractedFrac = progress ? Math.max(0, 1 - remainingFrac) : 0;
  const freedFrac = progress ? Math.min(1, Math.max(0, bytesFreed / totalSpan)) : 0;

  const extractedWidth = extractedFrac * 50;
  const remainingWidth = remainingFrac * 50;
  const freedWidth = freedFrac * 50;

  const primaryVerb =
    direction === "extract" ? STRINGS.progress.openedVerb : STRINGS.progress.compressedVerb;

  return (
    <div className={`fold-spacebar ${className}`.trim()}>
      <div className="fold-spacebar__legend">
        <div className="fold-spacebar__keys">
          <span className="fold-spacebar__key">
            <span className="fold-spacebar__swatch fold-spacebar__swatch--extracted" />
            <span>{primaryVerb}</span>
          </span>
          <span className="fold-spacebar__key">
            <span className="fold-spacebar__swatch fold-spacebar__swatch--remaining" />
            <span>{STRINGS.progress.remaining}</span>
          </span>
          <span className="fold-spacebar__key">
            <span className="fold-spacebar__swatch fold-spacebar__swatch--freed" />
            <span>{STRINGS.progress.spaceFreedLabel}</span>
          </span>
        </div>
        <Mono muted>
          {progress ? `${progress.done} / ${progress.total} files` : "0 / 0 files"}
        </Mono>
      </div>

      <div className="fold-spacebar__track-wrap">
        <div
          className="fold-spacebar__track"
          role="meter"
          aria-label="Space usage vs normal 2x peak"
          aria-valuenow={Math.round(extractedWidth + remainingWidth)}
          aria-valuemin={0}
          aria-valuemax={100}
        >
          <div
            className="fold-spacebar__seg fold-spacebar__seg--extracted"
            style={{ width: `${extractedWidth}%` }}
          />
          <div
            className="fold-spacebar__seg fold-spacebar__seg--remaining"
            style={{
              width: `${remainingWidth}%`,
              borderRightWidth: remainingWidth > 0 ? undefined : 0,
            }}
          />
          <div
            className="fold-spacebar__seg fold-spacebar__seg--freed"
            style={{
              width: `${freedWidth}%`,
              borderWidth: freedWidth > 0 ? undefined : 0,
            }}
          />
        </div>
        <div className="fold-spacebar__tick" title="Normal tool 2x peak">
          <span className="fold-spacebar__tick-line" />
          <Mono muted className="fold-spacebar__tick-label">
            2x normal
          </Mono>
        </div>
      </div>

      <div className="fold-spacebar__readout">
        <Mono>
          {`${primaryVerb} ${formatSpaceBytes(bytesExtracted)} / Remaining ${formatSpaceBytes(bytesLeft)} / Peak extra ${formatSpaceBytes(peakExtra)}`}
        </Mono>
        <Mono muted>{`Freed ${formatSpaceBytes(bytesFreed)}`}</Mono>
      </div>
    </div>
  );
}
