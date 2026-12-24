import React, { createContext, useCallback, useContext, useState } from "react";
import { AlertCircle, CheckCircle2, Info, TriangleAlert, X } from "lucide-react";

export type ToastVariant = "info" | "success" | "warning" | "error";

export interface ToastMessage {
  id: string;
  title: string;
  description?: string;
  variant?: ToastVariant;
  durationMs?: number;
}

export interface ToastProps {
  title: string;
  description?: string;
  variant?: ToastVariant;
  onDismiss?: () => void;
  className?: string;
}

const ICONS: Record<ToastVariant, React.ReactNode> = {
  info: <Info size={16} style={{ color: "var(--cn-accent)", flexShrink: 0, marginTop: 1 }} />,
  success: <CheckCircle2 size={16} style={{ color: "var(--cn-success)", flexShrink: 0, marginTop: 1 }} />,
  warning: <TriangleAlert size={16} style={{ color: "var(--cn-warning)", flexShrink: 0, marginTop: 1 }} />,
  error: <AlertCircle size={16} style={{ color: "var(--cn-danger)", flexShrink: 0, marginTop: 1 }} />,
};

export function Toast({
  title,
  description,
  variant = "info",
  onDismiss,
  className = "",
}: ToastProps) {
  return (
    <div role="status" className={`cn-toast cn-toast--${variant} ${className}`.trim()}>
      {ICONS[variant]}
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ fontWeight: 500, lineHeight: 1.35 }}>{title}</div>
        {description && (
          <div style={{ marginTop: 2, fontSize: 12, color: "var(--cn-text-secondary)", lineHeight: 1.4 }}>
            {description}
          </div>
        )}
      </div>
      {onDismiss && (
        <button
          type="button"
          onClick={onDismiss}
          aria-label="关闭提示"
          className="cn-icon-btn cn-icon-btn--xs"
        >
          <X size={14} />
        </button>
      )}
    </div>
  );
}

interface ToastContextValue {
  pushToast: (toast: Omit<ToastMessage, "id">) => string;
  dismissToast: (id: string) => void;
}

const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: React.ReactNode }) {
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const pushToast = useCallback(
    (toast: Omit<ToastMessage, "id">) => {
      const id = `toast-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      const entry: ToastMessage = { ...toast, id };
      setToasts((prev) => [...prev.slice(-4), entry]);
      const duration = toast.durationMs ?? 3200;
      if (duration > 0) {
        setTimeout(() => {
          setToasts((prev) => prev.filter((item) => item.id !== id));
        }, duration);
      }
      return id;
    },
    [],
  );

  return (
    <ToastContext.Provider value={{ pushToast, dismissToast }}>
      {children}
      {toasts.length > 0 && (
        <div className="cn-toast-viewport" aria-live="polite">
          {toasts.map((item) => (
            <Toast
              key={item.id}
              title={item.title}
              description={item.description}
              variant={item.variant}
              onDismiss={() => dismissToast(item.id)}
            />
          ))}
        </div>
      )}
    </ToastContext.Provider>
  );
}

export function useToast(): ToastContextValue {
  const ctx = useContext(ToastContext);
  if (!ctx) {
    return {
      pushToast: () => "",
      dismissToast: () => {},
    };
  }
  return ctx;
}
