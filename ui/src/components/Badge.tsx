import React from "react";

export type BadgeTone = "neutral" | "accent" | "safe" | "caution" | "destructive";

export interface BadgeProps {
  tone?: BadgeTone;
  icon?: React.ReactNode;
  children: React.ReactNode;
  className?: string;
}

export function Badge({ tone = "neutral", icon, children, className = "" }: BadgeProps) {
  return (
    <span className={`fold-badge fold-badge--${tone} ${className}`.trim()}>
      {icon && <span className="fold-badge__icon">{icon}</span>}
      <span>{children}</span>
    </span>
  );
}
