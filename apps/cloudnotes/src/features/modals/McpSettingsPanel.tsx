import type { McpServerStatus, WorkspaceSummary } from "@cloudnotes/shared-types";
import { Badge, Button, useToast } from "@cloudnotes/ui";
import {
  Check,
  Copy,
  Eye,
  EyeOff,
  Loader2,
  Plug,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  formatAppError,
  getMcpStatus,
  regenerateMcpToken,
  updateMcpConfig,
} from "@/lib/ipc";

export interface McpSettingsPanelProps {
  workspaces: WorkspaceSummary[];
}

type ClientSnippetTab = "json" | "codex" | "curl";

const EXPOSED_TOOLS = [
  { name: "list_workspaces", mode: "只读", desc: "列出所有允许访问的加密工作空间" },
  { name: "search_notes", mode: "只读", desc: "中文/拼音全文检索（SQLCipher FTS5）" },
  { name: "get_page_tree", mode: "只读", desc: "获取工作空间页面、文件夹与多维表树" },
  { name: "read_page", mode: "只读", desc: "读取指定页面的块内容与纯文本" },
  { name: "get_backlinks", mode: "只读", desc: "查询页面或块的双向链接反链" },
  { name: "list_databases", mode: "只读", desc: "列出工作空间内全部多维表" },
  { name: "query_database", mode: "只读", desc: "读取多维表的字段结构、视图与记录行" },
  { name: "create_page", mode: "写入", desc: "在指定工作空间新建文档或文件夹" },
  { name: "append_blocks", mode: "写入", desc: "向已有文档末尾追加段落/待办/标题块" },
  { name: "quick_capture", mode: "写入", desc: "追加一条速记到收集箱或今日日记" },
  { name: "create_database_row", mode: "写入", desc: "向多维表新增一条记录（自动建关联页）" },
  { name: "update_database_row", mode: "写入", desc: "更新多维表记录标题、图标或字段值" },
];

export function McpSettingsPanel({ workspaces }: McpSettingsPanelProps) {
  const { pushToast } = useToast();
  const [status, setStatus] = useState<McpServerStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [regenerating, setRegenerating] = useState(false);

  const [enabled, setEnabled] = useState(false);
  const [port, setPort] = useState(38741);
  const [readOnly, setReadOnly] = useState(false);
  const [allowedIds, setAllowedIds] = useState<string[]>([]);
  const [showToken, setShowToken] = useState(false);
  const [snippetTab, setSnippetTab] = useState<ClientSnippetTab>("json");
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const loadStatus = useCallback(async () => {
    setLoading(true);
    try {
      const s = await getMcpStatus();
      setStatus(s);
      setEnabled(s.config.enabled);
      setPort(s.config.port);
      setReadOnly(s.config.read_only);
      setAllowedIds(s.config.allowed_workspace_ids);
    } catch (err) {
      pushToast({
        title: "读取 MCP 服务状态失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  const handleSave = async () => {
    setSaving(true);
    try {
      const next = await updateMcpConfig({
        enabled,
        port: Number(port) || 38741,
        read_only: readOnly,
        allowed_workspace_ids: allowedIds,
      });
      setStatus(next);
      setEnabled(next.config.enabled);
      setPort(next.config.port);
      setReadOnly(next.config.read_only);
      setAllowedIds(next.config.allowed_workspace_ids);
      pushToast({
        title: next.running ? "本地 MCP Server 已启动并生效" : "MCP 服务配置已保存",
        description: next.running ? `监听地址：${next.endpoint_url}` : "MCP 监听已关闭",
        variant: "success",
      });
    } catch (err) {
      pushToast({
        title: "更新 MCP 配置失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setSaving(false);
    }
  };

  const handleRegenerate = async () => {
    setRegenerating(true);
    try {
      const next = await regenerateMcpToken();
      setStatus(next);
      pushToast({
        title: "已重新生成 MCP Bearer Token",
        description: "旧令牌已立即失效，请更新 AI 客户端配置。",
        variant: "success",
      });
    } catch (err) {
      pushToast({
        title: "重新生成令牌失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setRegenerating(false);
    }
  };

  const copyText = (key: string, text: string, label: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopiedKey(key);
      pushToast({ title: `已复制${label}`, variant: "success" });
      window.setTimeout(() => setCopiedKey((k) => (k === key ? null : k)), 1800);
    });
  };

  const endpointUrl = status?.endpoint_url ?? `http://127.0.0.1:${port}/mcp`;
  const token = status?.config.auth_token ?? "";

  const snippetContent = useMemo(() => {
    if (snippetTab === "codex") {
      return `[mcp_servers.cloudnotes]\nurl = "${endpointUrl}"\nhttp_headers = { Authorization = "Bearer ${token}" }`;
    }
    if (snippetTab === "curl") {
      return `curl -X POST "${endpointUrl}" \\\n  -H "Authorization: Bearer ${token}" \\\n  -H "Content-Type: application/json" \\\n  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'`;
    }
    return JSON.stringify(
      {
        mcpServers: {
          cloudnotes: {
            url: endpointUrl,
            headers: {
              Authorization: `Bearer ${token}`,
            },
          },
        },
      },
      null,
      2,
    );
  }, [snippetTab, endpointUrl, token]);

  const toggleWorkspaceAllowed = (wsId: string) => {
    setAllowedIds((prev) =>
      prev.includes(wsId) ? prev.filter((id) => id !== wsId) : [...prev, wsId],
    );
  };

  if (loading) {
    return (
      <div className="flex h-40 items-center justify-center gap-2 text-xs text-[var(--cn-text-muted)]">
        <Loader2 size={15} className="animate-spin" /> 正在读取本地 MCP 服务状态...
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <section className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Plug size={16} className="text-[var(--cn-accent)]" />
            <h4 className="m-0 text-sm font-semibold text-[var(--cn-text-primary)]">
              CloudNotes 本地 MCP Server（Streamable HTTP）
            </h4>
          </div>
          <Badge variant={status?.running ? "success" : "default"}>
            {status?.running ? `运行中 · ${status.endpoint_url}` : "已停止"}
          </Badge>
        </div>

        <p className="m-0 text-xs leading-relaxed text-[var(--cn-text-secondary)]">
          将 CloudNotes 加密知识库作为标准 MCP Server 暴露给本机 AI 工具（Antigravity、Claude
          Code、Cursor、Codex 等）。仅绑定回环地址{" "}
          <code className="rounded bg-[var(--cn-bg-subtle)] px-1 py-0.5 font-mono text-[11px]">
            127.0.0.1
          </code>
          ，并通过 Bearer Token 与 Rust 后端{" "}
          <code className="rounded bg-[var(--cn-bg-subtle)] px-1 py-0.5 font-mono text-[11px]">
            SecurityGuard
          </code>{" "}
          强制鉴权：只要 CloudNotes 处于 PIN 锁屏或深度锁定态，所有 MCP 调用将被立刻拒绝（错误码{" "}
          <code>-32001</code>）。
        </p>

        {status?.last_error && (
          <div className="flex items-center gap-2 rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2 text-xs text-[var(--cn-danger)]">
            <ShieldAlert size={14} />
            <span>{status.last_error}</span>
          </div>
        )}

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
            <span className="font-medium text-[var(--cn-text-primary)]">启用 MCP 服务</span>
            <input
              type="checkbox"
              checked={enabled}
              onChange={(e) => setEnabled(e.target.checked)}
              className="h-4 w-4 accent-[var(--cn-accent)]"
            />
          </label>

          <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
            <span className="font-medium text-[var(--cn-text-primary)]">仅只读模式</span>
            <input
              type="checkbox"
              checked={readOnly}
              onChange={(e) => setReadOnly(e.target.checked)}
              className="h-4 w-4 accent-[var(--cn-accent)]"
            />
          </label>

          <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-1.5 text-xs">
            <span className="shrink-0 font-medium text-[var(--cn-text-primary)]">本地端口</span>
            <input
              type="number"
              min={1024}
              max={65535}
              value={port}
              onChange={(e) => setPort(Number(e.target.value))}
              className="h-7 w-24 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-subtle)] px-2 text-right font-mono text-xs text-[var(--cn-text-primary)] outline-none focus:border-[var(--cn-accent)]"
            />
          </div>
        </div>

        <div className="space-y-1.5">
          <div className="text-xs font-medium text-[var(--cn-text-secondary)]">
            允许 AI 访问的工作空间（不勾选任何项表示允许全部已解锁空间）
          </div>
          <div className="flex flex-wrap gap-2">
            {workspaces.map((ws) => {
              const checked = allowedIds.includes(ws.id);
              return (
                <label
                  key={ws.id}
                  className={`flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs transition-colors ${
                    checked
                      ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                      : "border-[var(--cn-border)] bg-[var(--cn-bg-surface)] text-[var(--cn-text-secondary)]"
                  }`}
                >
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={() => toggleWorkspaceAllowed(ws.id)}
                    className="h-3.5 w-3.5 accent-[var(--cn-accent)]"
                  />
                  <span>{ws.icon || "📚"}</span>
                  <span>{ws.name}</span>
                </label>
              );
            })}
          </div>
        </div>

        <div className="space-y-1.5">
          <div className="text-xs font-medium text-[var(--cn-text-secondary)]">
            访问令牌（Bearer Token）
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <code className="min-w-0 flex-1 truncate rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-1.5 font-mono text-xs text-[var(--cn-text-primary)]">
              {showToken
                ? token
                : token
                  ? `${token.slice(0, 12)}••••••••••••••••••••••••${token.slice(-6)}`
                  : "未生成"}
            </code>
            <Button
              variant="secondary"
              size="sm"
              leftIcon={showToken ? <EyeOff size={13} /> : <Eye size={13} />}
              onClick={() => setShowToken((v) => !v)}
            >
              {showToken ? "隐藏" : "显示"}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              leftIcon={copiedKey === "token" ? <Check size={13} /> : <Copy size={13} />}
              onClick={() => copyText("token", token, "Bearer Token")}
            >
              复制
            </Button>
            <Button
              variant="ghost"
              size="sm"
              loading={regenerating}
              leftIcon={<RefreshCw size={13} />}
              onClick={() => void handleRegenerate()}
            >
              轮换令牌
            </Button>
          </div>
        </div>

        <div className="flex items-center justify-between pt-1">
          <span className="flex items-center gap-1.5 text-[11px] text-[var(--cn-text-muted)]">
            <ShieldCheck size={13} className="text-[var(--cn-success)]" />
            零明文落盘 · 解密仅在内存中完成
          </span>
          <Button variant="primary" size="sm" loading={saving} onClick={() => void handleSave()}>
            保存并应用 MCP 设置
          </Button>
        </div>
      </section>

      <section className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h4 className="m-0 text-sm font-semibold text-[var(--cn-text-primary)]">
            AI 客户端一键接入配置
          </h4>
          <div className="flex items-center gap-1">
            {(
              [
                { id: "json", label: "Antigravity / Cursor / Claude" },
                { id: "codex", label: "Codex TOML" },
                { id: "curl", label: "cURL 测试" },
              ] as const
            ).map((item) => (
              <button
                key={item.id}
                type="button"
                onClick={() => setSnippetTab(item.id)}
                className={`rounded-md px-2.5 py-1 text-xs ${
                  snippetTab === item.id
                    ? "bg-[var(--cn-accent-soft)] font-medium text-[var(--cn-accent)]"
                    : "text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
                }`}
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>

        <div className="relative">
          <pre className="m-0 overflow-x-auto rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-3 font-mono text-[11.5px] leading-relaxed text-[var(--cn-text-primary)]">
            {snippetContent}
          </pre>
          <div className="absolute top-2 right-2">
            <Button
              variant="secondary"
              size="sm"
              leftIcon={copiedKey === "snippet" ? <Check size={12} /> : <Copy size={12} />}
              onClick={() => copyText("snippet", snippetContent, "MCP 客户端配置")}
            >
              复制配置
            </Button>
          </div>
        </div>
      </section>

      <section className="space-y-2 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
        <h4 className="m-0 text-sm font-semibold text-[var(--cn-text-primary)]">
          已暴露的 MCP 工具列表（{EXPOSED_TOOLS.length} 项 + 2 项 Resources）
        </h4>
        <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
          {EXPOSED_TOOLS.map((t) => (
            <div
              key={t.name}
              className="flex items-center justify-between gap-2 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2.5 py-1.5 text-xs"
            >
              <div className="min-w-0">
                <div className="font-mono text-[11.5px] font-medium text-[var(--cn-text-primary)]">
                  {t.name}
                </div>
                <div className="truncate text-[11px] text-[var(--cn-text-muted)]">{t.desc}</div>
              </div>
              <Badge variant={t.mode === "写入" ? "warning" : "default"} size="sm">
                {t.mode}
              </Badge>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
