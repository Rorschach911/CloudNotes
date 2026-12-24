import React, { useEffect } from "react";
import { X } from "lucide-react";
import { IconButton } from "./IconButton";

export type ModalSize = "sm" | "md" | "lg" | "xl";

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  title?: React.ReactNode;
  footer?: React.ReactNode;
  size?: ModalSize;
  closeOnBackdrop?: boolean;
  showCloseButton?: boolean;
  className?: string;
  children: React.ReactNode;
}

export function Modal({
  open,
  onClose,
  title,
  footer,
  size = "md",
  closeOnBackdrop = true,
  showCloseButton = true,
  className = "",
  children,
}: ModalProps) {
  useEffect(() => {
    if (!open) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="cn-modal-backdrop"
      role="dialog"
      aria-modal="true"
      onMouseDown={(e) => {
        if (closeOnBackdrop && e.target === e.currentTarget) {
          onClose();
        }
      }}
    >
      <div className={`cn-modal cn-modal--${size} ${className}`.trim()}>
        {(title || showCloseButton) && (
          <div className="cn-modal-header">
            <h3 className="cn-modal-title">{title}</h3>
            {showCloseButton && (
              <IconButton label="关闭" size="sm" onClick={onClose}>
                <X size={16} />
              </IconButton>
            )}
          </div>
        )}
        <div className="cn-modal-body">{children}</div>
        {footer && <div className="cn-modal-footer">{footer}</div>}
      </div>
    </div>
  );
}
