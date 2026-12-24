import React, { useState } from "react";

export type TooltipSide = "top" | "bottom" | "left" | "right";

export interface TooltipProps {
  content: React.ReactNode;
  side?: TooltipSide;
  disabled?: boolean;
  children: React.ReactNode;
}

export function Tooltip({ content, side = "top", disabled = false, children }: TooltipProps) {
  const [visible, setVisible] = useState(false);

  if (disabled || !content) {
    return <>{children}</>;
  }

  return (
    <span
      className="cn-tooltip-wrap"
      onMouseEnter={() => setVisible(true)}
      onMouseLeave={() => setVisible(false)}
      onFocus={() => setVisible(true)}
      onBlur={() => setVisible(false)}
    >
      {children}
      {visible && (
        <span role="tooltip" className={`cn-tooltip-bubble cn-tooltip-bubble--${side}`}>
          {content}
        </span>
      )}
    </span>
  );
}
