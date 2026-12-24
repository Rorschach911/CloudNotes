import React from "react";

export interface EmptyStateProps {
  icon?: React.ReactNode;
  title: React.ReactNode;
  description?: React.ReactNode;
  action?: React.ReactNode;
  className?: string;
}

export function EmptyState({
  icon,
  title,
  description,
  action,
  className = "",
}: EmptyStateProps) {
  return (
    <div className={`cn-empty-state ${className}`.trim()}>
      {icon && <div className="cn-empty-state-icon">{icon}</div>}
      <h4 className="cn-empty-state-title">{title}</h4>
      {description && <p className="cn-empty-state-desc">{description}</p>}
      {action && <div style={{ marginTop: 6 }}>{action}</div>}
    </div>
  );
}
