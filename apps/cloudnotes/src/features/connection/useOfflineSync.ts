import { useEffect } from "react";
import { useToast } from "@cloudnotes/ui";
import { remoteAddress } from "@/lib/connection";
import { refreshSyncedEditors } from "@/lib/editorRegistry";
import { currentReplica, needsLogin, openOffline, syncOffline, useOffline } from "@/lib/offline";
import { useSecurityStore } from "@/stores/securityStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function useOfflineSync() {
  const { pushToast } = useToast();
  useEffect(() => {
    if (!remoteAddress()) return;
    const reconnect = () => {
      const { status } = useSecurityStore.getState();
      if (!status?.pin_only || status.lock_state !== "unlocked" || document.hidden) return;
      const current = currentReplica();
      if (!current) void openOffline();
      else if (!needsLogin(current)) void syncOffline();
    };
    window.addEventListener("online", reconnect);
    document.addEventListener("visibilitychange", reconnect);
    const unsubscribe = useOffline.subscribe(({ status }, previous) => {
      if (!status || status === previous.status || currentReplica() !== status ||
          useSecurityStore.getState().status?.lock_state !== "unlocked") return;
      const old = previous.status;
      if (needsLogin(status) && (!old || !needsLogin(old))) {
        pushToast({ title: "同步已暂停", description: "本机修改仍会保存。请从侧栏重新登录原账号。", variant: "info" });
      }
      if (!status.pin && status.ready.length && !old?.ready.length && status.online) {
        pushToast({ title: "设置本机离线 PIN", description: "在侧栏的离线同步中设置后，断网重启也能打开已缓存的笔记。", variant: "info" });
      }
      if (status.conflicts > (old?.conflicts ?? 0)) {
        pushToast({ title: "发现多端编辑冲突", description: "已保留冲突副本。请在侧栏的离线同步中查看。", variant: "info" });
      }
      const state = useWorkspaceStore.getState();
      const active = state.activeWorkspaceId;
      if (!active) return;
      // Workspace creation and private unlock are also reflected directly by
      // their own requests. Never let an older sync discard a newly created space.
      if (status.workspaces !== old?.workspaces && status.workspaces.some(ws => !state.workspaces.some(w => w.id === ws.id))) {
        useWorkspaceStore.setState({ workspaces: [...state.workspaces,
          ...status.workspaces.filter(ws => !state.workspaces.some(w => w.id === ws.id))] });
      }
      if (status.changed.includes(active) || (status.ready.includes(active) && !old?.ready.includes(active))) {
        useWorkspaceStore.setState({ remoteRevision: state.remoteRevision + 1 });
        refreshSyncedEditors(active);
        void Promise.allSettled([state.loadPageTree(), state.loadTrash(), state.loadTags()]);
      }
    });
    return () => {
      unsubscribe();
      window.removeEventListener("online", reconnect);
      document.removeEventListener("visibilitychange", reconnect);
    };
  }, [pushToast]);
}
