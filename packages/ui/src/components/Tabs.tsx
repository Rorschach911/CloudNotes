import React from "react";

export interface TabItem {
  key: string;
  label: React.ReactNode;
  icon?: React.ReactNode;
  badge?: React.ReactNode;
  disabled?: boolean;
}

export interface TabsProps {
  items: TabItem[];
  activeKey: string;
  onChange: (key: string) => void;
  variant?: "underline" | "pills";
  className?: string;
}

export function Tabs({
  items,
  activeKey,
  onChange,
  variant = "underline",
  className = "",
}: TabsProps) {
  return (
    <div
      role="tablist"
      className={`cn-tabs-list cn-tabs-list--${variant} ${className}`.trim()}
    >
      {items.map((item) => {
        const isActive = item.key === activeKey;
        return (
          <button
            key={item.key}
            type="button"
            role="tab"
            aria-selected={isActive}
            disabled={item.disabled}
            onClick={() => onChange(item.key)}
            className={`cn-tab-trigger ${isActive ? "cn-tab-trigger--active" : ""}`.trim()}
          >
            {item.icon}
            <span>{item.label}</span>
            {item.badge}
          </button>
        );
      })}
    </div>
  );
}
