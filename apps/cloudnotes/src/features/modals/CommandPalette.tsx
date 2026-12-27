import type { SearchHit, SearchScope } from "@cloudnotes/shared-types";
import { Badge, THEME_OPTIONS, useToast } from "@cloudnotes/ui";
import {
  Database,
  FilePlus2,
  FolderPlus,
  Loader2,
  Lock,
  Palette,
  Plug,
  RefreshCw,
  Search,
  Settings,
  Sparkles,
  Trash2,
} from "lucide-react";
import React, { useEffect, useMemo, useRef, useState } from "react";
import { formatRelativeTime, splitHighlightedSegments } from "@/lib/format";
import { createDatabase, formatAppError, isTauriRuntime, searchWorkspace, safeInvoke } from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

const SCOPES: { id: SearchScope; label: string }[] = [
  { id: "all", label: "全部" },
  { id: "title_only", label: "仅标题" },
  { id: "content_only", label: "仅正文" },
  { id: "attachment_only", label: "仅附件" },
];

interface QuickAction {
  id: string;
  label: string;
  keywords: string;
  shortcut?: string;
  icon: React.ReactNode;
  run: () => void | Promise<void>;
}

export function CommandPalette() {
  const { pushToast } = useToast();
  const open = useUiStore((s) => s.commandPaletteOpen);
  const setOpen = useUiStore((s) => s.setCommandPaletteOpen);
  const theme = useUiStore((s) => s.theme);
  const setTheme = useUiStore((s) => s.setTheme);
  const setQuickCaptureOpen = useUiStore((s) => s.setQuickCaptureOpen);
  const openSettings = useUiStore((s) => s.openSettings);
  const setTrashOpen = useUiStore((s) => s.setTrashOpen);
  const setUnlockWorkspaceModalId = useUiStore((s) => s.setUnlockWorkspaceModalId);

  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const tags = useWorkspaceStore(s => s.tags);
  const createPage = useWorkspaceStore((s) => s.createPage);
  const loadPageTree = useWorkspaceStore((s) => s.loadPageTree);
  const switchWorkspace = useWorkspaceStore((s) => s.switchWorkspace);
  const triggerSync = useWorkspaceStore((s) => s.triggerSync);

  const openPage = useTabsStore((s) => s.openPage);
  const resetForWorkspace = useTabsStore((s) => s.resetForWorkspace);

  const lock = useSecurityStore((s) => s.lock);
  const immediateDeep = useSecurityStore((s) => s.status?.policy.immediate_deep_lock ?? false);

  const inputRef = useRef<HTMLInputElement | null>(null);
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<SearchScope>("all");
  const [everywhere, setEverywhere] = useState(false);
  const [tag, setTag] = useState("");
  const [days, setDays] = useState(0);
  const [history, setHistory] = useState<string[]>([]);
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [selectedIdx, setSelectedIdx] = useState(0);

  useEffect(() => {
    let live = true;
    setHistory([]);
    setTag("");
    if (open && activeWorkspaceId) {
      void safeInvoke<string[]>("search_history", { workspaceId: activeWorkspaceId, term: null })
        .then(list => { if (live) setHistory(list); }, () => {});
    }
    return () => { live = false; };
  }, [open, activeWorkspaceId]);

  useEffect(() => {
    if (open) {
      setQuery("");
      setHits([]);
      setSelectedIdx(0);
      setTimeout(() => inputRef.current?.focus(), 20);
    }
  }, [open]);

  // Debounced real search_workspace call (Chinese + Pinyin + FTS)
  useEffect(() => {
    if (!open) { setHits([]); setQuery(""); return; }
    const trimmed = query.trim();
    if (!trimmed) {
      setHits([]);
      setSearching(false);
      return;
    }

    let cancelled = false;
    setHits([]);
    setSearching(true);
    const timer = window.setTimeout(() => {
      void searchWorkspace({
        query: trimmed,
        workspace_ids: everywhere ? workspaces.filter(ws => !ws.is_locked).map(ws => ws.id)
          : activeWorkspaceId ? [activeWorkspaceId] : null,
        tag_ids: !everywhere && tag ? [tag] : null,
        updated_since: days ? Date.now() - days * 86_400_000 : null,
        scope,
        limit: 25,
      })
        .then((res) => {
          if (!cancelled) {
            setHits(res);
            setSelectedIdx(0);
            setSearching(false);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setHits([]);
            setSearching(false);
          }
        });
    }, 150);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, query, scope, activeWorkspaceId, everywhere, workspaces, tag, days]);

  const actions = useMemo<QuickAction[]>(() => {
    const current = THEME_OPTIONS.findIndex((option) => option.mode === theme);
    const nextTheme = THEME_OPTIONS[(current + 1) % THEME_OPTIONS.length];

    const base: QuickAction[] = [
      {
        id: "new-doc",
        label: "新建文档",
        keywords: "new doc document xinjian wendang 新建文档",
        shortcut: "Ctrl+T",
        icon: <FilePlus2 size={15} />,
        run: async () => {
          if (!activeWorkspaceId) return;
          const page = await createPage({
            workspace_id: activeWorkspaceId,
            node_type: "document",
            title: "无标题文档",
          });
          openPage({
            workspaceId: activeWorkspaceId,
            pageId: page.id,
            title: page.title,
            icon: page.icon,
          });
        },
      },
      {
        id: "new-folder",
        label: "新建文件夹",
        keywords: "new folder wenjianjia 新建文件夹",
        icon: <FolderPlus size={15} />,
        run: async () => {
          if (!activeWorkspaceId) return;
          const folder = await createPage({
            workspace_id: activeWorkspaceId,
            node_type: "folder",
            title: "新建文件夹",
            icon: "📁",
          });
          openPage({
            workspaceId: activeWorkspaceId,
            pageId: folder.id,
            title: folder.title,
            icon: folder.icon,
          });
        },
      },
      {
        id: "new-database",
        label: "新建多维表",
        keywords: "new database table kanban duoweibiao dwb 多维表 看板",
        icon: <Database size={15} />,
        run: async () => {
          if (!activeWorkspaceId) return;
          const db = await createDatabase({
            workspace_id: activeWorkspaceId,
            title: "未命名多维表",
            icon: "🗂️",
            is_inline: false,
          });
          await loadPageTree(activeWorkspaceId);
          if (db.database.page_id) {
            openPage({
              workspaceId: activeWorkspaceId,
              pageId: db.database.page_id,
              title: db.database.title,
              icon: db.database.icon,
            });
          }
        },
      },
      {
        id: "open-mcp-settings",
        label: "配置本地 MCP Server（AI 工具接入）",
        keywords: "mcp server ai claude cursor codex antigravity 接入",
        icon: <Plug size={15} />,
        run: () => openSettings("mcp"),
      },
      {
        id: "quick-capture",
        label: "打开速记窗口",
        keywords: "quick capture suji 速记",
        shortcut: "Ctrl+Shift+N",
        icon: <Sparkles size={15} />,
        run: () => setQuickCaptureOpen(true),
      },
      {
        id: "lock",
        label: "立即锁定 CloudNotes",
        keywords: "lock suoding 锁屏 锁定",
        shortcut: "Ctrl+Shift+L",
        icon: <Lock size={15} />,
        run: () => void lock(immediateDeep),
      },
      {
        id: "theme",
        label: `切换主题 · ${nextTheme.label}`,
        keywords: "theme dark light warm klein zhuti 主题 深色 暖纸 雾紫极光",
        icon: <Palette size={15} />,
        run: () => setTheme(nextTheme.mode),
      },
      {
        id: "sync",
        label: "立即执行云端同步",
        keywords: "sync cloud tongbu 同步",
        icon: <RefreshCw size={15} />,
        run: async () => {
          try {
            const report = await triggerSync();
            pushToast({
              title: "同步完成",
              description: `推送 ${report.pushed_ops} / 拉取 ${report.pulled_ops}`,
              variant: "success",
            });
          } catch (err) {
            pushToast({ title: "同步失败", description: formatAppError(err), variant: "error" });
          }
        },
      },
      {
        id: "trash",
        label: "打开回收站",
        keywords: "trash recycle huishouzhan 回收站",
        icon: <Trash2 size={15} />,
        run: () => setTrashOpen(true),
      },
      {
        id: "settings",
        label: "打开设置面板",
        keywords: "settings config shezhi 设置",
        icon: <Settings size={15} />,
        run: () => openSettings("security"),
      },
    ];

    for (const ws of workspaces) {
      if (ws.id === activeWorkspaceId) continue;
      base.push({
        id: `ws-${ws.id}`,
        label: `切换工作空间：${ws.icon || "📚"} ${ws.name}`,
        keywords: `workspace switch qiehuan ${ws.name}`,
        icon: <span className="text-sm">{ws.icon || "📚"}</span>,
        run: async () => {
          if (ws.is_locked) {
            setUnlockWorkspaceModalId(ws.id);
            return;
          }
          await switchWorkspace(ws.id);
          resetForWorkspace(ws.id);
        },
      });
    }

    return isTauriRuntime() ? base : base.filter(({ id }) => id !== "open-mcp-settings" && id !== "sync");
  }, [
    theme,
    setTheme,
    activeWorkspaceId,
    createPage,
    openPage,
    setQuickCaptureOpen,
    lock,
    immediateDeep,
    triggerSync,
    pushToast,
    setTrashOpen,
    openSettings,
    workspaces,
    setUnlockWorkspaceModalId,
    switchWorkspace,
    resetForWorkspace,
  ]);

  const filteredActions = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return actions.slice(0, 8);
    return actions.filter(
      (a) => a.label.toLowerCase().includes(q) || a.keywords.toLowerCase().includes(q),
    );
  }, [actions, query]);

  type CombinedItem =
    | { kind: "hit"; hit: SearchHit }
    | { kind: "action"; action: QuickAction };

  const combinedItems = useMemo<CombinedItem[]>(() => {
    const list: CombinedItem[] = hits.map((hit) => ({ kind: "hit", hit }));
    for (const action of filteredActions) {
      list.push({ kind: "action", action });
    }
    return list;
  }, [hits, filteredActions]);

  const executeItem = async (item: CombinedItem) => {
    setOpen(false);
    if (item.kind === "action") {
      void item.action.run();
      return;
    }
    const { hit } = item;
    if (activeWorkspaceId && query.trim()) {
      void safeInvoke("search_history", { workspaceId: activeWorkspaceId, term: query.trim() }).catch(() => {});
    }
    if (hit.workspace_id !== activeWorkspaceId) {
      try {
        const target = await switchWorkspace(hit.workspace_id);
        if (target.is_locked || useWorkspaceStore.getState().activeWorkspaceId !== target.id) return;
        resetForWorkspace(target.id);
      } catch (err) {
        pushToast({ title: "切换工作空间失败", description: formatAppError(err), variant: "error" });
        return;
      }
    }
    const node = useWorkspaceStore.getState().pageTree.find(n => n.id === hit.page_id);
    openPage({
      workspaceId: hit.workspace_id,
      pageId: hit.page_id,
      title: node?.title ?? hit.title,
      icon: node?.icon ?? null,
      blockId: hit.block_id ?? null,
    });
  };

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-[85] flex items-start justify-center bg-[var(--cn-bg-overlay)] px-4 pt-[10vh] backdrop-blur-xs"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setOpen(false);
      }}
    >
      <div
        className="flex w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] shadow-2xl"
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.target instanceof HTMLSelectElement) return;
          if (e.key === "Escape") {
            e.preventDefault();
            setOpen(false);
          } else if (e.key === "ArrowDown") {
            e.preventDefault();
            setSelectedIdx((i) => Math.min(combinedItems.length - 1, i + 1));
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setSelectedIdx((i) => Math.max(0, i - 1));
          } else if (e.key === "Enter" && combinedItems[selectedIdx]) {
            e.preventDefault();
            executeItem(combinedItems[selectedIdx]);
          }
        }}
      >
        {/* Search Input Row */}
        <div className="flex items-center gap-2.5 border-b border-[var(--cn-border)] px-4 py-3">
          {searching ? (
            <Loader2 size={18} className="shrink-0 animate-spin text-[var(--cn-accent)]" />
          ) : (
            <Search size={18} className="shrink-0 text-[var(--cn-text-muted)]" />
          )}
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索笔记、拼音首字母、附件名称，或输入快捷命令..."
            className="min-w-0 flex-1 border-0 bg-transparent text-sm text-[var(--cn-text-primary)] outline-none placeholder:text-[var(--cn-text-muted)]"
          />
          <kbd className="rounded border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--cn-text-muted)]">
            ESC
          </kbd>
        </div>

        {/* Scope Filter Pills */}
        <div className="flex flex-wrap items-center gap-1.5 border-b border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-4 py-2">
          <span className="text-[11px] text-[var(--cn-text-muted)]">范围：</span>
          {SCOPES.map((s) => (
            <button
              key={s.id}
              type="button"
              onClick={() => setScope(s.id)}
              className={`rounded-full px-2.5 py-0.5 text-xs transition-colors ${
                scope === s.id
                  ? "bg-[var(--cn-accent)] text-[var(--cn-accent-fg)] font-medium"
                  : "text-[var(--cn-text-secondary)] hover:bg-[var(--cn-bg-hover)]"
              }`}
            >
              {s.label}
            </button>
          ))}
        </div>

        <div className="flex flex-wrap items-center gap-3 border-b border-[var(--cn-border)] px-4 py-2 text-xs text-[var(--cn-text-secondary)]">
          <select aria-label="搜索工作区" value={everywhere ? "all" : "current"} onChange={e => setEverywhere(e.target.value === "all")}>
            <option value="current">当前工作区</option><option value="all">所有已解锁工作区</option>
          </select>
          {!everywhere && <select className="max-w-36" aria-label="筛选标签" value={tag} onChange={e => setTag(e.target.value)}>
            <option value="">全部标签</option>
            {tags.map(t => <option key={t.id} value={t.id}>{t.name}</option>)}
          </select>}
          <select aria-label="更新时间" value={days} onChange={e => setDays(Number(e.target.value))}>
            <option value={0}>不限时间</option><option value={1}>24 小时内</option>
            <option value={7}>近 7 天</option><option value={30}>近 30 天</option>
          </select>
          <button type="button" className="ml-auto text-[var(--cn-accent)]" onClick={() => {
            setOpen(false);
            useUiStore.getState().setLibraryOpen(true);
          }}>资料管理</button>
        </div>
        {!query && history.length > 0 && <div className="flex flex-wrap gap-2 px-4 pt-3 text-xs">
          {history.map(term => <button type="button" key={term} className="max-w-32 truncate rounded bg-[var(--cn-bg-hover)] px-2 py-1"
            onClick={() => { setQuery(term); inputRef.current?.focus(); }}>{term}</button>)}
          <button type="button" className="text-[var(--cn-text-muted)]" onClick={() => {
            void safeInvoke("search_history", { workspaceId: activeWorkspaceId, term: "" })
              .then(() => setHistory([]), err => pushToast({ title: formatAppError(err), variant: "error" }));
          }}>清空搜索记录</button>
        </div>}

        {/* Results List */}
        <div className="max-h-[55vh] overflow-y-auto p-2">
          {combinedItems.length === 0 ? (
            <div className="py-12 text-center text-xs text-[var(--cn-text-muted)]">
              未找到匹配的加密笔记或命令
            </div>
          ) : (
            <div className="space-y-1">
              {hits.length > 0 && (
                <div className="px-2 pt-1 text-[11px] font-semibold text-[var(--cn-text-muted)]">
                  全文检索结果（中文 + 拼音）
                </div>
              )}

              {combinedItems.map((item, idx) => {
                const selected = idx === selectedIdx;
                if (item.kind === "hit") {
                  const { hit } = item;
                  const segments = splitHighlightedSegments(hit.snippet, hit.highlights);
                  return (
                    <button
                      key={`hit-${hit.page_id}-${hit.block_id ?? "page"}-${idx}`}
                      type="button"
                      onMouseEnter={() => setSelectedIdx(idx)}
                      onClick={() => executeItem(item)}
                      className={`flex w-full flex-col gap-1 rounded-lg px-3 py-2 text-left transition-colors ${
                        selected ? "bg-[var(--cn-accent-soft)]" : "hover:bg-[var(--cn-bg-hover)]"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate text-xs font-semibold text-[var(--cn-text-primary)]">
                          {everywhere && <span className="mr-2 text-[var(--cn-text-muted)]">{workspaces.find(w => w.id === hit.workspace_id)?.name}</span>}
                          {hit.title || "无标题"}
                        </span>
                        <div className="flex shrink-0 items-center gap-1.5">
                          <Badge variant="default" size="sm">
                            {hit.entity_type.startsWith("attachment")
                              ? "附件"
                              : hit.block_id
                                ? "内容块"
                                : "页面"}
                          </Badge>
                          <span className="text-[10px] text-[var(--cn-text-muted)]">
                            {formatRelativeTime(hit.updated_at)}
                          </span>
                        </div>
                      </div>
                      {hit.snippet && (
                        <div className="line-clamp-2 text-xs leading-relaxed text-[var(--cn-text-secondary)]">
                          {segments.map((seg, sIdx) =>
                            seg.highlighted ? (
                              <mark key={sIdx} className="cn-mark">
                                {seg.text}
                              </mark>
                            ) : (
                              <React.Fragment key={sIdx}>{seg.text}</React.Fragment>
                            ),
                          )}
                        </div>
                      )}
                    </button>
                  );
                }

                const showActionHeader = idx === hits.length && filteredActions.length > 0;
                return (
                  <React.Fragment key={`act-${item.action.id}`}>
                    {showActionHeader && (
                      <div className="px-2 pt-2 text-[11px] font-semibold text-[var(--cn-text-muted)]">
                        快捷系统命令
                      </div>
                    )}
                    <button
                      type="button"
                      onMouseEnter={() => setSelectedIdx(idx)}
                      onClick={() => executeItem(item)}
                      className={`flex w-full items-center justify-between gap-2 rounded-lg px-3 py-2 text-left text-xs transition-colors ${
                        selected
                          ? "bg-[var(--cn-accent-soft)] text-[var(--cn-accent)] font-medium"
                          : "text-[var(--cn-text-primary)] hover:bg-[var(--cn-bg-hover)]"
                      }`}
                    >
                      <span className="flex items-center gap-2">
                        {item.action.icon}
                        <span>{item.action.label}</span>
                      </span>
                      {item.action.shortcut && (
                        <kbd className="rounded border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--cn-text-muted)]">
                          {item.action.shortcut}
                        </kbd>
                      )}
                    </button>
                  </React.Fragment>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
