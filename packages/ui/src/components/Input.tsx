import React, { useId } from "react";

export type InputSize = "sm" | "md" | "lg";

export interface InputProps extends Omit<React.InputHTMLAttributes<HTMLInputElement>, "size"> {
  label?: string;
  hint?: string;
  error?: string;
  inputSize?: InputSize;
  leftIcon?: React.ReactNode;
  rightElement?: React.ReactNode;
}

export const Input = React.forwardRef<HTMLInputElement, InputProps>(function Input(
  {
    label,
    hint,
    error,
    inputSize = "md",
    leftIcon,
    rightElement,
    className = "",
    id,
    ...rest
  },
  ref,
) {
  const autoId = useId();
  const inputId = id ?? autoId;

  return (
    <div className={`cn-input-field ${className}`.trim()}>
      {label && (
        <label htmlFor={inputId} className="cn-input-label">
          {label}
        </label>
      )}
      <div
        className={`cn-input-wrap cn-input-wrap--${inputSize} ${error ? "cn-input-wrap--error" : ""}`.trim()}
      >
        {leftIcon && <span style={{ display: "inline-flex", color: "var(--cn-text-muted)" }}>{leftIcon}</span>}
        <input ref={ref} id={inputId} className="cn-input" aria-invalid={Boolean(error)} {...rest} />
        {rightElement}
      </div>
      {error ? (
        <span className="cn-input-error" role="alert">
          {error}
        </span>
      ) : hint ? (
        <span className="cn-input-hint">{hint}</span>
      ) : null}
    </div>
  );
});
