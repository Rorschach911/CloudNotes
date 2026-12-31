import { logoutCurrentSession, SwitchConnection } from "@/features/connection/ConnectionGate";
import { Button } from "@cloudnotes/ui";
import { LogOut } from "lucide-react";
import React, { useEffect, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { ChangePassword } from "@/features/account/PersonalAccount";
import { WebAccountContext } from "@/features/account/shared";
import { formatAppError, getSecurityStatus } from "@/lib/ipc";
import { hasRecentlyReturnedToForeground, isBiometricWindowActive } from "@/lib/biometric";
import { lastLogin, rememberLogin, updateRememberedAccount } from "@/lib/loginMemory";
import { currentReplica, LOCAL_CACHE_LOCKED, lockOffline, needsLogin, useOffline } from "@/lib/offline";
import {
  currentWebUser, hasWebSession, readWebSession, setWebSession, SESSION_ENDED,
  VAULT_LOCKED, VAULT_QUICK_LOCKED, watchWebSession, webPost, type WebSessionUser, type WebUser,
} from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { BiometricEnrollPrompt } from "./BiometricEnrollPrompt";
import { LoginForm } from "./ServerLogin";

const screen = "cn-auth-screen grid h-full place-items-center overflow-y-auto bg-[var(--cn-bg-app)] p-5";

export function WebSession({ children }: { children: React.ReactNode }) {
  const [user, setUser] = useState<WebSessionUser | null | undefined>(() => currentReplica() ? currentWebUser() : undefined);
  const [error, setError] = useState("");
  const [sessionEnded, setSessionEnded] = useState(false);

  const open = (session: WebSessionUser | null) => {
    setWebSession(session);
    setUser(session);
    setError("");
  };

  useEffect(() => {
    let active = true;
    const reset = () => {
      active = false;
      setSessionEnded(true);
      void lockOffline(false).catch(() => {});
      open(null);
      useSecurityStore.setState({ ...useSecurityStore.getInitialState(), isTauri: false });
      useWorkspaceStore.getState().clearAllDecryptedState();
      useTabsStore.getState().clearAll();
      useUiStore.getState().closeAllModals();
      useUiStore.getState().setActiveTocHeadings([]);
      useUiStore.getState().setActiveWordStats({ words: 0, chars: 0, blocks: 0 });
    };
    const stopWatching = watchWebSession();
    window.addEventListener(SESSION_ENDED, reset);
    if (!currentReplica()) void readWebSession()
      .then((session) => {
        if (!active) return;
        if (session && lastLogin()?.id !== session.id) void rememberLogin(session, "password", session.username);
        open(session);
      })
      .catch((err) => {
        if (active) {
          setError(formatAppError(err));
          setUser(null);
        }
      });
    return () => {
      active = false;
      stopWatching();
      window.removeEventListener(SESSION_ENDED, reset);
    };
  }, []);

  useEffect(() => {
    if (user && !useOffline.getState().localUnlock) void updateRememberedAccount(user);
  }, [user]);

  if (user === undefined) {
    return (
      <div className={screen} role="status">
        <CloudNotesLogo size={72} alt="正在连接 CloudNotes" />
      </div>
    );
  }
  if (!user) return <LoginForm onLogin={open} initialError={error} allowAutoPromptOnMount={!sessionEnded} />;

  const update = (changes: Partial<WebUser>) => {
    setUser((current) => current && current.id === user.id ? { ...current, ...changes } : current);
  };
  return (
    <WebAccountContext.Provider value={{ user, update }}>
      {user.must_change ? (
        <main className={screen}>
          <div className="cn-auth-change w-full max-w-sm space-y-4">
            <h1 className="m-0 flex items-center gap-2 break-all text-lg font-semibold">
              <CloudNotesLogo size={44} /> {user.username}
            </h1>
            <SwitchConnection />
            <ChangePassword />
            <LogoutButton />
          </div>
        </main>
      ) : (
        <>
          {children}
          <BiometricEnrollPrompt user={user} />
        </>
      )}
    </WebAccountContext.Provider>
  );
}

export function LogoutButton() {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const logout = async () => {
    const cache = currentReplica();
    if (cache && !cache.pending && !window.confirm("退出登录将移除此设备上的加密缓存。若仅想暂时离开，请选择锁定。确认退出？")) return;
    setBusy(true);
    try {
      await logoutCurrentSession();
    } catch (err) {
      setError(formatAppError(err));
      setBusy(false);
    }
  };
  return (
    <div className="text-center">
      <Button leftIcon={<LogOut size={14} />} variant="ghost" size="sm" loading={busy}
        onClick={() => void logout()}>退出登录</Button>
      {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
    </div>
  );
}

/** Poll without extending the server's idle timeout. Only real interactions keep it alive. */
export function useWebLock() {
  const web = useSecurityStore((s) => !s.isTauri);
  useEffect(() => {
    if (!web) return;
    let active = true;
    let lastSent = 0;
    let lastInput = Date.now();
    const lockLocally = (quick = false) => {
      if (!active) return;
      useSecurityStore.getState().handleLockEvent({
        lock_state: quick ? "quick_locked" : "deep_locked", reason: "web_lock", lockout_until: null,
      });
    };
    const unsubscribe = useSecurityStore.subscribe(({ status }, old) => {
      if (status?.lock_state === "unlocked" && old.status?.lock_state !== "unlocked") lastInput = Date.now();
    });
    const expired = () => {
      const status = useSecurityStore.getState().status;
      const timeout = status?.policy.auto_lock_idle_secs ?? 0;
      if (currentReplica() && timeout && Date.now() - lastInput >= timeout * 1000) {
        lockLocally();
        return true;
      }
      return false;
    };
    const verify = async (fromReturn = false) => {
      const previous = useSecurityStore.getState().status;
      const cache = currentReplica();
      if (!previous || expired() || (cache && (!cache.online || needsLogin(cache) || useOffline.getState().localUnlock))) return;
      try {
        if (!previous.initialized) {
          if (!await hasWebSession() && active) window.dispatchEvent(new Event(SESSION_ENDED));
          return;
        }
        const status = await getSecurityStatus();
        if (!active || previous !== useSecurityStore.getState().status) return;
        // A remote lock may escalate to a deep lock. Never unlock a tab from a poll.
        if (status.lock_state !== "unlocked" && previous.lock_state !== status.lock_state) {
          void lockOffline().catch(() => {});
          // 区分后台轮询发现的锁定与用户切回前台时撞上的锁定，避免后台/空闲自动弹出生物认证
          const returnedFromBackground = fromReturn && isBiometricWindowActive() && hasRecentlyReturnedToForeground();
          useSecurityStore.setState({
            status,
            lastLockReason: returnedFromBackground ? "web_lock_return" : "web_lock",
            onboardingActive: false,
          });
        }
      } catch {
        const idle = previous.policy.auto_lock_idle_secs;
        if (idle && Date.now() - lastInput >= idle * 1000) lockLocally();
      }
    };
    const onLock = (event: Event) => {
      lockLocally(event.type === VAULT_QUICK_LOCKED);
      if (event.type !== LOCAL_CACHE_LOCKED) void verify(false);
    };
    const onReturnVerify = () => {
      void verify(isBiometricWindowActive());
    };
    const activity = (event: Event) => {
      const status = useSecurityStore.getState().status;
      if (!event.isTrusted || document.hidden || status?.lock_state !== "unlocked" || expired()) return;
      lastInput = Date.now();
      const idle = status.policy.auto_lock_idle_secs;
      if (lastInput - lastSent >= (idle ? Math.min(30_000, idle * 500) : 30_000)) {
        lastSent = lastInput;
        void webPost("activity").catch(() => {});
      }
    };
    const events = ["pointerdown", "keydown", "input", "wheel", "touchmove"];
    for (const name of events) window.addEventListener(name, activity, { passive: true, capture: true });
    const timer = window.setInterval(() => void verify(false), 15_000);
    window.addEventListener(LOCAL_CACHE_LOCKED, onLock);
    window.addEventListener(VAULT_LOCKED, onLock);
    window.addEventListener(VAULT_QUICK_LOCKED, onLock);
    window.addEventListener("pageshow", onReturnVerify);
    window.addEventListener("focus", onReturnVerify);
    document.addEventListener("visibilitychange", onReturnVerify);
    return () => {
      active = false;
      unsubscribe();
      window.clearInterval(timer);
      for (const name of events) window.removeEventListener(name, activity, true);
      window.removeEventListener(LOCAL_CACHE_LOCKED, onLock);
      window.removeEventListener(VAULT_LOCKED, onLock);
      window.removeEventListener(VAULT_QUICK_LOCKED, onLock);
      window.removeEventListener("pageshow", onReturnVerify);
      window.removeEventListener("focus", onReturnVerify);
      document.removeEventListener("visibilitychange", onReturnVerify);
    };
  }, [web]);
}
