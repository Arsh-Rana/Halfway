import { useState } from "react";
import { RotateCcw } from "lucide-react";
import { STRINGS } from "../strings";
import { Button } from "./Button";
import { Card } from "./Card";
import { Mono } from "./Mono";
import { StartupRecoveryInfo } from "../types";

export interface ResumeCardProps {
  recovery: StartupRecoveryInfo;
  disabled?: boolean;
  hideActions?: boolean;
  onResume: () => void;
  onStopAndKeep: () => void;
  className?: string;
}

function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(1024));
  return `${(bytes / Math.pow(1024, i)).toFixed(i === 0 ? 0 : 2)} ${units[i]}`;
}

export function ResumeCard({
  recovery,
  disabled = false,
  hideActions = false,
  onResume,
  onStopAndKeep,
  className = "",
}: ResumeCardProps) {
  const [showDetails, setShowDetails] = useState(false);

  const total = recovery.completed_count + recovery.remaining_count;
  const fallbackSummary =
    recovery.direction === "compress"
      ? `Compression was interrupted. ${recovery.completed_count.toLocaleString()} of ${total.toLocaleString()} files are safely packed. The rest remain untouched.`
      : `Extraction was interrupted. ${recovery.completed_count.toLocaleString()} of ${total.toLocaleString()} files are safely extracted. The archive still contains the rest.`;
  const calmSummary = recovery.report.plain_language_summary || fallbackSummary;

  const lastRecordTime =
    recovery.last_record_epoch_ms !== null
      ? new Date(recovery.last_record_epoch_ms).toLocaleString()
      : "Unknown";

  return (
    <Card
      tone="caution"
      compact
      className={`fold-resume-card ${className}`.trim()}
      title={STRINGS.resume.title}
      headerRight={
        <Button
          size="sm"
          variant="ghost"
          onClick={() => setShowDetails((v) => !v)}
        >
          {showDetails ? "Hide details" : "Show details"}
        </Button>
      }
    >
      <p className="fold-resume-card__summary">{calmSummary}</p>
      {recovery.pause_reason && (
        <Mono muted>{STRINGS.resume.pauseReason(recovery.pause_reason)}</Mono>
      )}

      <div className="fold-resume-card__facts">
        <div className="fold-resume-card__fact">
          <span className="field__label">File</span>
          <Mono truncate>{recovery.archive_name}</Mono>
        </div>
        <div className="fold-resume-card__fact">
          <span className="field__label">{`${STRINGS.resume.completed} / ${STRINGS.resume.remaining}`}</span>
          <Mono>
            {`${recovery.completed_count.toLocaleString()} done / ${recovery.remaining_count.toLocaleString()} left`}
          </Mono>
        </div>
        <div className="fold-resume-card__fact">
          <span className="field__label">{STRINGS.resume.freed}</span>
          <Mono>{formatBytes(recovery.bytes_freed)}</Mono>
        </div>
        <div className="fold-resume-card__fact">
          <span className="field__label">Last saved</span>
          <Mono>{lastRecordTime}</Mono>
        </div>
      </div>

      {showDetails && (
        <div className="fold-resume-card__details">
          <Mono muted>{recovery.report.plain_language_summary}</Mono>
          {recovery.report.completed_items.length > 0 && (
            <Mono muted truncate>
              {`Finished (${recovery.report.completed_items.length}): ${recovery.report.completed_items.slice(0, 4).join(", ")}`}
            </Mono>
          )}
          {recovery.report.remaining_items.length > 0 && (
            <Mono muted truncate>
              {`Left (${recovery.report.remaining_items.length}): ${recovery.report.remaining_items.slice(0, 4).join(", ")}`}
            </Mono>
          )}
        </div>
      )}

      {!hideActions && (
        <div className="row wrap">
          <Button
            size="sm"
            variant="caution"
            disabled={disabled}
            icon={<RotateCcw size={16} strokeWidth={1.5} />}
            onClick={onResume}
          >
            {STRINGS.resume.continueBtn}
          </Button>
          <Button size="sm" disabled={disabled} onClick={onStopAndKeep}>
            {STRINGS.resume.stopKeepBtn}
          </Button>
        </div>
      )}
    </Card>
  );
}
