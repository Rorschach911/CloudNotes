import { ToastProvider, useToast } from "@cloudnotes/ui";
import { Loader2 } from "lucide-react";
import React, { useEffect } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { ConnectionGate, SwitchConnection } from "@/features/connection/ConnectionGate";
import { SecurityAlert } from "@/features/account/SecurityAlert";
import { WebSession, useWebLock } from "@/features/lock/WebSession";
import { LockScreen } from "@/features/lock/LockScreen";
import { OnboardingWizard } from "@/features/lock/OnboardingWizard";
import { CommandPalette } from "@/features/modals/CommandPalette";
import { LibraryModal } from "@/features/library/LibraryModal";
import { QuickCaptureModal } from "@/features/modals/QuickCaptureModal";
import { IncomingShareModal } from "@/features/modals/IncomingShareModal";
import { DesktopUpdateNotice } from "@/features/modals/DesktopUpdates";
import { SettingsModal } from "@/features/modals/SettingsModal";
import { TrashModal } from "@/features/modals/TrashModal";
import { WorkspaceModals } from "@/features/modals/WorkspaceModals";
import { DesktopShell } from "@/layouts/desktop/DesktopShell";
import { WorkbenchProvider } from "@/features/workspace/WorkbenchProvider";
import { MobileShell } from "@/layouts/mobile/MobileShell";
import { useMobileNavigation } from "@/layouts/mobile/navigation";
import { installBiometricWindowTracker } from "@/lib/biometric";
import { remoteAddress } from "@/lib/connection";
import { emitPageBlocksSynced, flushAllEditors, refreshSyncedEditors } from "@/lib/editorRegistry";
import { useGlobalShortcuts, useResponsiveMobile, useThemeSync } from "@/lib/hooks";
import {
  formatAppError,
  isTauriRuntime,
  onOpenQuickCapture,
  onPageBlocksSynced,
  onPageTreeChanged,
  onSecurityLockChanged,
  onSyncProgress,
  onWorkspaceSwitched,
} from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";
import { currentReplica } from "@/lib/offline";
import { useOfflineSync } from "@/features/connection/useOfflineSync";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

function CloudNotesAppInner() {
  const { pushToast } = useToast();
  const isMobile = useResponsiveMobile();
  useWebLock();
  useOfflineSync();
  const bootstrapError = useSecurityStore((s) => s.error);

  const status = useSecurityStore((s) => s.status);
  const initializedOnce = useSecurityStore((s) => s.initializedOnce);
  const onboardingActive = useSecurityStore((s) => s.onboardingActive);
  const refreshStatus = useSecurityStore((s) => s.refreshStatus);
  const handleLockEvent = useSecurityStore((s) => s.handleLockEvent);

  const loadWorkspaces = useWorkspaceStore((s) => s.loadWorkspaces);
  const loadPageTree = useWorkspaceStore((s) => s.loadPageTree);
  const handleSyncProgressEvent = useWorkspaceStore((s) => s.handleSyncProgressEvent);
  const clearAllDecryptedState = useWorkspaceStore((s) => s.clearAllDecryptedState);

  const clearAllTabs = useTabsStore((s) => s.clearAll);
  const resetForWorkspace = useTabsStore((s) => s.resetForWorkspace);
  const closeAllModals = useUiStore((s) => s.closeAllModals);
  const setQuickCaptureOpen = useUiStore((s) => s.setQuickCaptureOpen);

  const isUnlockedWorkspaceReady = Boolean(
    status && status.initialized && status.pin_only && !onboardingActive && status.lock_state === "unlocked",
  );

  useEffect(() => {
    if (!isTauriRuntime()) document.title = isUnlockedWorkspaceReady ? "CloudNotes" : "CloudNotes - 已锁定";
  }, [isUnlockedWorkspaceReady]);

  // Register global keyboard shortcuts only when unlocked
  useGlobalShortcuts(isUnlockedWorkspaceReady);
  useMobileNavigation(isUnlockedWorkspaceReady, isMobile);

  // StrictMode must not race a second server bootstrap against the native open.
  const bootstrapped = React.useRef(false);
  useEffect(() => {
    if (bootstrapped.current) return;
    bootstrapped.current = true;
    if (!currentReplica()) void refreshStatus();
  }, [refreshStatus]);

  // Flush mounted editors on window blur / beforeunload
  useEffect(() => {
    const handleBlur = () => {
      void flushAllEditors();
    };
    window.addEventListener("blur", handleBlur);
    return () => window.removeEventListener("blur", handleBlur);
  }, []);

  // Subscribe to all Rust Tauri backend events
  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      const fns = await Promise.all([
        onSecurityLockChanged((ev) => {
          // Tray and global shortcuts still come from the native host. They must
          // lock the selected server session, never copy local vault state into it.
          if (remoteAddress()) {
            const state = useSecurityStore.getState();
            if (ev.lock_state !== "unlocked" && state.status?.lock_state === "unlocked") {
              void state.lock(ev.lock_state === "deep_locked");
            }
            return;
          }
          handleLockEvent(ev);
          if (ev.lock_state !== "unlocked") {
            clearAllDecryptedState();
            clearAllTabs();
            closeAllModals();
          }
        }),
        onPageBlocksSynced((ev) => {
          emitPageBlocksSynced(ev);
        }),
        onPageTreeChanged((ev) => {
          const curWs = useWorkspaceStore.getState().activeWorkspaceId;
          if (curWs && curWs === ev.workspace_id) {
            void loadPageTree(curWs);
          }
        }),
        onSyncProgress((ev) => {
          handleSyncProgressEvent(ev);
          const state = useWorkspaceStore.getState();
          // A failed cycle can still have committed earlier packs.
          if ((ev.pulled_ops > 0 || ev.state === "error") && state.activeWorkspaceId === ev.workspace_id &&
              useSecurityStore.getState().status?.lock_state === "unlocked") {
            refreshSyncedEditors(ev.workspace_id);
            void Promise.allSettled([state.loadPageTree(), state.loadTrash(), state.loadTags(), state.loadSyncStatus()]);
          }
        }),
        onWorkspaceSwitched((ev) => {
          if (useSecurityStore.getState().status?.lock_state === "unlocked") {
            void loadWorkspaces(ev.workspace_id);
            resetForWorkspace(ev.workspace_id);
          }
        }),
        onOpenQuickCapture(() => {
          if (useSecurityStore.getState().status?.lock_state === "unlocked") {
            setQuickCaptureOpen(true);
          }
        }),
      ]);

      if (!active) {
        fns.forEach((fn) => fn());
      } else {
        unlisteners.push(...fns);
      }
    };

    void setup();
    return () => {
      active = false;
      unlisteners.forEach((fn) => fn());
    };
  }, [
    handleLockEvent,
    clearAllDecryptedState,
    clearAllTabs,
    closeAllModals,
    loadPageTree,
    handleSyncProgressEvent,
    loadWorkspaces,
    resetForWorkspace,
    setQuickCaptureOpen,
  ]);

  // Load workspaces when unlocked; wipe decrypted state immediately when locked!
  useEffect(() => {
    if (!isUnlockedWorkspaceReady) {
      clearAllDecryptedState();
      useUiStore.getState().setActiveTocHeadings([]);
      useUiStore.getState().setActiveWordStats({ words: 0, chars: 0, blocks: 0 });
      clearAllTabs();
      closeAllModals();
      return;
    }

    void loadWorkspaces(status?.active_workspace_id ?? null)
      .catch((err) => {
        pushToast({
          title: "加载加密工作空间失败",
          description: formatAppError(err),
          variant: "error",
        });
      });
  }, [
    isUnlockedWorkspaceReady,
    status?.active_workspace_id,
    loadWorkspaces,
    clearAllDecryptedState,
    clearAllTabs,
    closeAllModals,
    pushToast,
  ]);

  // Boot splash while fetching initial SecurityStatus
  if (!initializedOnce || !status) {
    return (
      <div className="flex h-full w-full flex-col items-center justify-center gap-3 bg-[var(--cn-bg-app)]">
        <CloudNotesLogo size={72} />
        {bootstrapError ? (
          <>
            <p role="alert" className="text-sm text-[var(--cn-danger)]">{bootstrapError}</p>
            <button type="button" onClick={() => void refreshStatus()}>重试</button>
            <SwitchConnection />
          </>
        ) : (
          <div role="status" className="flex items-center gap-2 text-sm text-[var(--cn-text-secondary)]">
            <Loader2 size={16} className="animate-spin text-[var(--cn-accent)]" />
            {isTauriRuntime() ? "正在连接 CloudNotes 本地零知识加密引擎..." : "正在连接 CloudNotes 服务器…"}
          </div>
        )}
      </div>
    );
  }

  // SECURITY BOUNDARY 1: Uninitialized or Onboarding active -> render ONLY OnboardingWizard
  if (!status.initialized || onboardingActive) {
    return <OnboardingWizard />;
  }

  // SECURITY BOUNDARY 2: Locked -> COMPLETELY UNMOUNT workspace/editor DOM tree; render ONLY LockScreen!
  if (!status.pin_only || status.lock_state !== "unlocked") {
    return <LockScreen />;
  }

  // Unlocked Workspace Shell (Desktop / Mobile Adaptive) + Feature Modals
  return (
    <>
      <WorkbenchProvider>
        {isMobile ? <MobileShell /> : <DesktopShell />}
      </WorkbenchProvider>
      <CommandPalette />
      <LibraryModal />
      <QuickCaptureModal />
      <IncomingShareModal />
      <DesktopUpdateNotice />
      <TrashModal />
      <WorkspaceModals />
      <SettingsModal />
    </>
  );
}

class AppErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: React.ErrorInfo) {
    console.error("[CloudNotes ErrorBoundary]", error, info.componentStack);
  }

  render() {
    if (this.state.error) {
      return (
        <div className="flex h-full w-full flex-col items-center justify-center gap-4 bg-[var(--cn-bg-app)] p-6 text-center">
          <div className="max-w-lg rounded-xl border border-[var(--cn-danger)] bg-[var(--cn-bg-surface)] p-6 shadow-md">
            <h2 className="m-0 text-base font-semibold text-[var(--cn-danger)]">
              界面渲染遇到异常
            </h2>
            <p className="mt-2 break-all font-mono text-xs text-[var(--cn-text-secondary)]">
              {this.state.error.message || String(this.state.error)}
            </p>
            <button
              type="button"
              onClick={() => {
                this.setState({ error: null });
                window.location.reload();
              }}
              className="mt-4 rounded-lg bg-[var(--cn-accent)] px-4 py-2 text-xs font-medium text-white"
            >
              重新加载界面
            </button>
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}

function ActiveClient() {
  const app = <ToastProvider><CloudNotesAppInner /></ToastProvider>;
  return isTauriRuntime() ? app : <WebSession>{app}<SecurityAlert /></WebSession>;
}

export default function App() {
  useThemeSync();
  useEffect(() => {
    installBiometricWindowTracker();
  }, []);
  return (
    <AppErrorBoundary>
      <ConnectionGate><ActiveClient /></ConnectionGate>
    </AppErrorBoundary>
  );
}
