import React from "react";
import type { BlockColorKey } from "@cloudnotes/shared-types";
import { getHighlightBgVar, getTextColorVar } from "../theme";

export type BadgeVariant = "default" | "accent" | "success" | "warning" | "danger";
export type BadgeSize = "sm" | "md";

export interface BadgeProps extends React.HTMLAttributes<HTMLSpanElement> {
  variant?: BadgeVariant;
  size?: BadgeSize;
  colorKey?: BlockColorKey;
}

export function Badge({
  variant = "default",
  size = "sm",
  colorKey,
  style,
  className = "",
  children,
  ...rest
}: BadgeProps) {
  const colorStyle: React.CSSProperties | undefined =
    colorKey && colorKey !== "default"
      ? {
          backgroundColor: getHighlightBgVar(colorKey),
          color: getTextColorVar(colorKey),
        }
      : undefined;

  return (
    <span
      className={`cn-badge cn-badge--${variant} cn-badge--${size} ${className}`.trim()}
      style={{ ...colorStyle, ...style }}
      {...rest}
    >
      {children}
    </span>
  );
}
