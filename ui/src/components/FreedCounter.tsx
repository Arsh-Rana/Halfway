import { Mono } from "./Mono";
import { JournalIndicator } from "./JournalIndicator";
import { formatSpaceBytes } from "./SpaceBar";
import { ProgressEvent } from "../types";

export interface FreedCounterProps {
  progress: ProgressEvent | null;
  journalSeq: number | null;
  journalPulseKey: number;
  paused?: boolean;
  pauseReason?: string | null;
  className?: string;
}

export function FreedCounter({
  progress,
  journalSeq,
  journalPulseKey,
  paused = false,
  pauseReason = null,
  className = "",
}: FreedCounterProps) {
  const freed = progress?.bytes_freed ?? 0;
  const remaining = progress?.bytes_left ?? 0;
  const processed = progress?.bytes_processed ?? 0;
  const done = progress?.done ?? 0;
  const total = progress?.total ?? 0;
  const pct = total > 0 ? Math.round((done / total) * 100) : 0;

  return (
    <div className={`fold-freed-counter ${className}`.trim()}>
      <div className="fold-freed-counter__top">
        <div className="fold-freed-counter__primary">
          <span className="field__label">Space freed</span>
          <Mono className="fold-freed-counter__value">{formatSpaceBytes(freed)}</Mono>
        </div>
        <JournalIndicator lastRecord={journalSeq} pulseKey={journalPulseKey} />
      </div>

      <div className="fold-freed-counter__metrics">
        <div className="fold-freed-counter__cell">
          <span className="field__label">Files</span>
          <Mono>{`${done.toLocaleString()} / ${total.toLocaleString()} (${pct}%)`}</Mono>
        </div>
        <div className="fold-freed-counter__cell">
          <span className="field__label">Remaining</span>
          <Mono>{formatSpaceBytes(remaining)}</Mono>
        </div>
        <div className="fold-freed-counter__cell">
          <span className="field__label">Processed</span>
          <Mono>{formatSpaceBytes(processed)}</Mono>
        </div>
      </div>

      {paused && (
        <Mono muted>{pauseReason ? `Paused: ${pauseReason}` : "Paused safely"}</Mono>
      )}
    </div>
  );
}
