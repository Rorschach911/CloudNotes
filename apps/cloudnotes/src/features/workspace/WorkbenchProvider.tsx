import React, { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { useToast } from "@cloudnotes/ui";
import { subscribePageBlocksSynced } from "@/lib/editorRegistry";
import { formatAppError } from "@/lib/ipc";
import { createTemplateNote, getOverview, localDate, taskList, type Overview } from "@/lib/workbench";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useTabsStore } from "@/stores/tabsStore";

interface WorkbenchState {
  data: Overview | null;
  error: string | null;
  refresh: () => Promise<void>;
  today: string;
}
const Context = createContext<WorkbenchState>({ data: null, error: null, refresh: async () => {}, today: "" });
export const useWorkbench = () => useContext(Context);

export function WorkbenchProvider({ children }: { children: React.ReactNode }) {
  const active = useWorkspaceStore(s => s.workspaces.find(ws => ws.id === s.activeWorkspaceId && !ws.is_locked));
  const workspaceId = active?.id;
  const home = useTabsStore(s => !s.activeTabId);
  const loadPageTree = useWorkspaceStore(s => s.loadPageTree);
  const remoteRevision = useWorkspaceStore(s => s.remoteRevision);
  const { pushToast } = useToast();
  const [result, setResult] = useState<{ id: string; data: Overview } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [today, setToday] = useState(() => localDate());
  const data = result?.id === workspaceId ? result?.data ?? null : null;
  const request = useRef(0);
  const refresh = useCallback(async () => {
    if (!workspaceId || useWorkspaceStore.getState().activeWorkspaceId !== workspaceId) return;
    const serial = ++request.current;
    try {
      const data = await getOverview(workspaceId);
      if (serial !== request.current) return;
      setResult({ id: workspaceId, data });
      setError(null);
    } catch (err) {
      if (serial === request.current) setError(formatAppError(err));
    }
  }, [workspaceId]);

  useEffect(() => {
    setResult(null);
    setError(null);
    return () => { request.current++; };
  }, [workspaceId]);

  useEffect(() => {
    if (home || !data || remoteRevision) void refresh();
    if (home && workspaceId) void loadPageTree(workspaceId).catch(() => {});
  }, [workspaceId, home, refresh, loadPageTree, remoteRevision]);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const unsubscribe = subscribePageBlocksSynced(ev => {
      if (ev.workspace_id !== workspaceId) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        void refresh();
        if (home) void loadPageTree(workspaceId).catch(() => {});
      }, 1200);
    });
    return () => { unsubscribe(); clearTimeout(timer); };
  }, [workspaceId, refresh, home, loadPageTree]);

  const daily = data?.preferences.daily;
  const weekly = data?.preferences.weekly;
  useEffect(() => {
    if (!workspaceId || (!daily && !weekly)) return;
    let live = true;
    void Promise.all([
      daily && createTemplateNote(workspaceId, "daily", true),
      weekly && createTemplateNote(workspaceId, "weekly", true),
    ]).then(async () => {
      if (live) await loadPageTree(workspaceId);
    }).catch(err => {
      if (live) pushToast({ title: "自动创建笔记失败", description: formatAppError(err), variant: "error" });
    });
    return () => { live = false; };
  }, [workspaceId, daily, weekly, today, loadPageTree, pushToast]);

  // The timer runs only in an unlocked shell, without periodic network
  // requests that would extend a remote login. Toast text is privacy-safe.
  const notified = useRef(new Set<string>());
  useEffect(() => {
    const reminders = taskList(data?.tasks ?? [], "open", today)
      .filter(t => t.dueAt !== null && t.remindMinutes !== null);
    const check = () => {
      setToday(localDate());
      const due = reminders.filter(t => {
        const key = [workspaceId, t.block.id, t.dueAt, t.remindMinutes].join("/");
        if (notified.current.has(key) || Date.now() < t.dueAt! - t.remindMinutes! * 60000) return false;
        notified.current.add(key);
        return true;
      });
      if (due.length) pushToast({ title: "待办提醒", description: "有 " + due.length + " 项待办需要关注，请查看工作台。", durationMs: 10000 });
    };
    check();
    const timer = setInterval(check, 30000);
    document.addEventListener("visibilitychange", check);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", check);
    };
  }, [workspaceId, data, today, pushToast]);

  return <Context.Provider value={{ data, error, refresh, today }}>{children}</Context.Provider>;
}
