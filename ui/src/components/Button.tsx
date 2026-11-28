import React from "react";

export type ButtonVariant =
  | "default"
  | "primary"
  | "safe"
  | "caution"
  | "destructive"
  | "ghost";

export type ButtonSize = "sm" | "md";

export interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: React.ReactNode;
}

export function Button({
  variant = "default",
  size = "md",
  icon,
  children,
  className = "",
  type = "button",
  ...rest
}: ButtonProps) {
  return (
    <button
      type={type}
      className={`fold-btn fold-btn--${variant} fold-btn--${size} ${className}`.trim()}
      {...rest}
    >
      {icon && <span className="fold-btn__icon">{icon}</span>}
      {children && <span>{children}</span>}
    </button>
  );
}
