import React from "react";

export type CardTone = "default" | "safe" | "caution" | "destructive";

export interface CardProps {
  title?: string;
  headerRight?: React.ReactNode;
  tone?: CardTone;
  compact?: boolean;
  className?: string;
  children: React.ReactNode;
}

export function Card({
  title,
  headerRight,
  tone = "default",
  compact = false,
  className = "",
  children,
}: CardProps) {
  return (
    <section
      className={`fold-card fold-card--${tone} ${compact ? "fold-card--compact" : ""} ${className}`.trim()}
    >
      {(title || headerRight) && (
        <div className="fold-card__header">
          {title && <h2 className="fold-card__title">{title}</h2>}
          {headerRight && <div className="fold-card__right">{headerRight}</div>}
        </div>
      )}
      {children}
    </section>
  );
}
