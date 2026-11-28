import React, { useEffect, useRef, useState } from "react";
import { Button } from "./Button";

export interface HoldToConfirmButtonProps {
  label: string;
  confirmLabel?: string;
  holdMs?: number;
  disabled?: boolean;
  forceReducedMotion?: boolean;
  onConfirm: () => void;
  className?: string;
}

export function HoldToConfirmButton({
  label,
  confirmLabel = "Confirm",
  holdMs = 1200,
  disabled = false,
  forceReducedMotion,
  onConfirm,
  className = "",
}: HoldToConfirmButtonProps) {
  const [holding, setHolding] = useState(false);
  const [awaitingStepTwo, setAwaitingStepTwo] = useState(false);
  const [systemReducedMotion, setSystemReducedMotion] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
      : false
  );

  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
      return;
    }
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    setSystemReducedMotion(mq.matches);
    const onChange = (ev: MediaQueryListEvent) => setSystemReducedMotion(ev.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  const reducedMotion = forceReducedMotion ?? systemReducedMotion;

  function clearTimer() {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }

  useEffect(() => {
    return () => clearTimer();
  }, []);

  useEffect(() => {
    setHolding(false);
    setAwaitingStepTwo(false);
    clearTimer();
  }, [disabled, label, reducedMotion]);

  function startHold() {
    if (disabled || holding) return;
    setHolding(true);
    clearTimer();
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      setHolding(false);
      onConfirm();
    }, holdMs);
  }

  function cancelHold() {
    if (!holding && timerRef.current === null) return;
    clearTimer();
    setHolding(false);
  }

  if (reducedMotion) {
    if (awaitingStepTwo) {
      return (
        <div className={`row ${className}`.trim()}>
          <Button
            variant="destructive"
            disabled={disabled}
            onClick={() => {
              setAwaitingStepTwo(false);
              onConfirm();
            }}
          >
            {confirmLabel}
          </Button>
          <Button disabled={disabled} onClick={() => setAwaitingStepTwo(false)}>
            Cancel
          </Button>
        </div>
      );
    }

    return (
      <Button
        variant="default"
        disabled={disabled}
        className={className}
        onClick={() => setAwaitingStepTwo(true)}
      >
        {label}
      </Button>
    );
  }

  function handlePointerDown(e: React.PointerEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (e.pointerType === "mouse" && e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.focus();
    startHold();
  }

  function handleKeyDown(e: React.KeyboardEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      if (!e.repeat) {
        startHold();
      }
    }
  }

  function handleKeyUp(e: React.KeyboardEvent<HTMLButtonElement>) {
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      cancelHold();
    }
  }

  return (
    <button
      type="button"
      disabled={disabled}
      className={`fold-hold-btn ${holding ? "fold-hold-btn--holding" : ""} ${className}`.trim()}
      aria-label={`${label}. Hold for ${(holdMs / 1000).toFixed(1)} seconds to confirm.`}
      onPointerDown={handlePointerDown}
      onPointerUp={cancelHold}
      onPointerCancel={cancelHold}
      onPointerLeave={cancelHold}
      onKeyDown={handleKeyDown}
      onKeyUp={handleKeyUp}
      onBlur={cancelHold}
      onClick={(e) => e.preventDefault()}
    >
      <span
        className="fold-hold-btn__fill"
        style={{
          clipPath: holding ? "inset(0 0% 0 0)" : "inset(0 100% 0 0)",
          transition: holding
            ? `clip-path ${holdMs}ms linear`
            : "clip-path var(--duration-fast) var(--ease-out)",
        }}
        aria-hidden="true"
      >
        <span className="fold-hold-btn__fill-text">{label}</span>
      </span>
      <span className="fold-hold-btn__text">{label}</span>
    </button>
  );
}
