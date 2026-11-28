export type ProgressTone = "accent" | "safe" | "caution" | "destructive";

export interface ProgressBarProps {
  value: number;
  tone?: ProgressTone;
  label?: string;
  readout?: string;
  className?: string;
}

export function ProgressBar({
  value,
  tone = "safe",
  label,
  readout,
  className = "",
}: ProgressBarProps) {
  const clamped = Math.max(0, Math.min(100, value));
  return (
    <div className={`fold-progress ${className}`.trim()}>
      {(label || readout) && (
        <div className="fold-progress__meta">
          <span className="fold-progress__label">{label}</span>
          <span className="fold-progress__readout">{readout}</span>
        </div>
      )}
      <div
        className="fold-progress__track"
        role="progressbar"
        aria-valuenow={clamped}
        aria-valuemin={0}
        aria-valuemax={100}
      >
        <div
          className={`fold-progress__fill fold-progress__fill--${tone}`}
          style={{ transform: `scaleX(${clamped / 100})` }}
        />
      </div>
    </div>
  );
}
