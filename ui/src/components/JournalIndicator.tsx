export interface JournalIndicatorProps {
  lastRecord: number | null;
  pulseKey: number;
  className?: string;
}

export function JournalIndicator({
  lastRecord,
  pulseKey,
  className = "",
}: JournalIndicatorProps) {
  const tooltip =
    lastRecord !== null
      ? `Last synced record #${lastRecord}`
      : "Journal idle (no synced records)";

  return (
    <div
      className={`fold-journal ${className}`.trim()}
      title={tooltip}
      aria-label={tooltip}
    >
      <span
        key={pulseKey}
        className={`fold-journal__dot ${pulseKey > 0 ? "fold-journal__dot--pulse" : ""}`.trim()}
      />
      <span className="fold-journal__label">Journal</span>
    </div>
  );
}
