import React from "react";

export type IconButtonSize = "xs" | "sm" | "md" | "lg";
export type IconButtonVariant = "ghost" | "danger";

export interface IconButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  size?: IconButtonSize;
  variant?: IconButtonVariant;
  active?: boolean;
  label: string;
}

export const IconButton = React.forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  {
    size = "sm",
    variant = "ghost",
    active = false,
    label,
    className = "",
    type = "button",
    title,
    children,
    ...rest
  },
  ref,
) {
  const classes = [
    "cn-icon-btn",
    `cn-icon-btn--${size}`,
    variant === "danger" ? "cn-icon-btn--danger" : "",
    active ? "cn-icon-btn--active" : "",
    className,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <button
      ref={ref}
      type={type}
      aria-label={label}
      title={title ?? label}
      aria-pressed={active || undefined}
      className={classes}
      {...rest}
    >
      {children}
    </button>
  );
});
