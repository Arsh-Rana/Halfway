import { FileStatus } from "../types";

export interface FileStatusGlyphProps {
  status: FileStatus;
}

export function FileStatusGlyph({ status }: FileStatusGlyphProps) {
  return (
    <span
      className={`fold-status-glyph fold-status-glyph--${status}`}
      aria-label={`Status: ${status}`}
      title={status}
    >
      {status === "waiting" && (
        <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
          <circle
            cx="6"
            cy="6"
            r="3.75"
            fill="none"
            stroke="var(--text-muted)"
            strokeWidth="1.25"
            opacity="0.7"
          />
        </svg>
      )}
      {status === "decoding" && (
        <svg
          className="fold-status-glyph__spinner"
          width="12"
          height="12"
          viewBox="0 0 12 12"
          aria-hidden="true"
        >
          <circle
            cx="6"
            cy="6"
            r="4.25"
            fill="none"
            stroke="var(--border-strong)"
            strokeWidth="1.5"
          />
          <path
            d="M6 1.75 A4.25 4.25 0 0 1 10.25 6"
            fill="none"
            stroke="var(--accent)"
            strokeWidth="1.5"
            strokeLinecap="round"
          />
        </svg>
      )}
      {status === "verifying" && (
        <svg
          className="fold-status-glyph__spinner"
          width="12"
          height="12"
          viewBox="0 0 12 12"
          aria-hidden="true"
        >
          <circle
            cx="6"
            cy="6"
            r="4.25"
            fill="none"
            stroke="var(--border-strong)"
            strokeWidth="1.5"
          />
          <path
            d="M6 1.75 A4.25 4.25 0 0 1 10.25 6"
            fill="none"
            stroke="var(--caution)"
            strokeWidth="1.5"
            strokeLinecap="round"
          />
        </svg>
      )}
      {status === "done" && (
        <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
          <path
            className="fold-status-glyph__check"
            d="M2.25 6.3 L4.85 8.9 L9.75 3.3"
            fill="none"
            stroke="var(--safe)"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      )}
      {status === "failed" && (
        <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
          <path
            d="M3 3 L9 9 M9 3 L3 9"
            fill="none"
            stroke="var(--destructive)"
            strokeWidth="1.75"
            strokeLinecap="round"
          />
        </svg>
      )}
    </span>
  );
}
