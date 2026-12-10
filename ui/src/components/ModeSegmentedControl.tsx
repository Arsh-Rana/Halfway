import React, { useId, useRef } from "react";
import { Direction, OperationMode, SpaceSaverProbeResult } from "../types";
import { STRINGS } from "../strings";

export interface ModeSegmentedControlProps {
  value: OperationMode;
  onChange: (mode: OperationMode) => void;
  direction?: Direction;
  spaceSaverProbe?: SpaceSaverProbeResult | null;
  disabled?: boolean;
  className?: string;
}

interface ModeOption {
  value: OperationMode;
  label: string;
  tone: "safe" | "caution" | "destructive";
  extractDesc: string;
  compressDesc: string;
}

const OPTIONS: ModeOption[] = [
  {
    value: "Safe",
    label: STRINGS.modes.Safe,
    tone: "safe",
    extractDesc: STRINGS.preflight.previewSafeOpen,
    compressDesc: STRINGS.preflight.previewSafeCompress,
  },
  {
    value: "SpaceSaver",
    label: STRINGS.modes.SpaceSaver,
    tone: "caution",
    extractDesc: "Frees space as each checked file is saved.",
    compressDesc: "Removes each original file only after the compressed copy is checked.",
  },
  {
    value: "MoveOnFinish",
    label: STRINGS.modes.MoveOnFinish,
    tone: "destructive",
    extractDesc: STRINGS.preflight.previewMove,
    compressDesc: STRINGS.preflight.previewMove,
  },
];

export function ModeSegmentedControl({
  value,
  onChange,
  direction = "extract",
  spaceSaverProbe = null,
  disabled = false,
  className = "",
}: ModeSegmentedControlProps) {
  const groupId = useId();
  const descId = `${groupId}-desc`;
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const spaceSaverUnsupported = spaceSaverProbe !== null && !spaceSaverProbe.supported;
  const effectiveValue: OperationMode =
    value === "SpaceSaver" && spaceSaverUnsupported ? "Safe" : value;

  const activeIndex = Math.max(
    0,
    OPTIONS.findIndex((o) => o.value === effectiveValue)
  );
  const activeOption = OPTIONS[activeIndex];

  function isOptionDisabled(opt: ModeOption): boolean {
    return disabled || (opt.value === "SpaceSaver" && spaceSaverUnsupported);
  }

  function moveSelection(startIndex: number, step: 1 | -1) {
    for (let offset = 1; offset <= OPTIONS.length; offset += 1) {
      const idx = (startIndex + step * offset + OPTIONS.length) % OPTIONS.length;
      const candidate = OPTIONS[idx];
      if (!isOptionDisabled(candidate)) {
        onChange(candidate.value);
        buttonRefs.current[idx]?.focus();
        return;
      }
    }
  }

  function handleKeyDown(e: React.KeyboardEvent<HTMLButtonElement>, idx: number) {
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      e.preventDefault();
      moveSelection(idx, 1);
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      e.preventDefault();
      moveSelection(idx, -1);
    } else if (e.key === "Home") {
      e.preventDefault();
      moveSelection(OPTIONS.length - 1, 1);
    } else if (e.key === "End") {
      e.preventDefault();
      moveSelection(0, -1);
    }
  }

  return (
    <div className={`fold-segmented ${className}`.trim()}>
      <div
        role="radiogroup"
        aria-label="Operation mode"
        aria-describedby={effectiveValue !== "Safe" ? descId : undefined}
        className="fold-segmented__track"
      >
        <span
          aria-hidden="true"
          className={`fold-segmented__indicator fold-segmented__indicator--${activeOption.tone}`}
          style={{ transform: `translateX(${activeIndex * 100}%)` }}
        />
        {OPTIONS.map((opt, idx) => {
          const checked = opt.value === effectiveValue;
          const optDisabled = isOptionDisabled(opt);
          return (
            <button
              key={opt.value}
              ref={(el) => {
                buttonRefs.current[idx] = el;
              }}
              type="button"
              role="radio"
              aria-checked={checked}
              aria-disabled={optDisabled || undefined}
              disabled={optDisabled}
              tabIndex={checked ? 0 : -1}
              className={`fold-segmented__option ${
                checked ? `fold-segmented__option--${opt.tone}` : ""
              }`.trim()}
              onClick={() => {
                if (!optDisabled) onChange(opt.value);
              }}
              onKeyDown={(e) => handleKeyDown(e, idx)}
            >
              {opt.label}
            </button>
          );
        })}
      </div>

      {effectiveValue !== "Safe" && (
        <p id={descId} className="fold-segmented__desc" aria-live="polite">
          {direction === "extract" ? activeOption.extractDesc : activeOption.compressDesc}
        </p>
      )}

      {spaceSaverUnsupported && spaceSaverProbe && (
        <p className="fold-segmented__probe-reason fold-mono">
          {`Space-saver disabled: ${spaceSaverProbe.reason}`}
        </p>
      )}
    </div>
  );
}
