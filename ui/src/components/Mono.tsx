import React from "react";

export interface MonoProps {
  children: React.ReactNode;
  muted?: boolean;
  truncate?: boolean;
  block?: boolean;
  className?: string;
}

export function Mono({
  children,
  muted = false,
  truncate = false,
  block = false,
  className = "",
}: MonoProps) {
  const Tag = block ? "div" : "span";
  return (
    <Tag
      className={`fold-mono ${muted ? "fold-mono--muted" : ""} ${
        truncate ? "fold-mono--truncate" : ""
      } ${block ? "fold-mono--block" : ""} ${className}`.trim()}
    >
      {children}
    </Tag>
  );
}
