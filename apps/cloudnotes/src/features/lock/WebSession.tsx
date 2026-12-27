import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { Button } from "@cloudnotes/ui";
import { LogOut } from "lucide-react";
import React, { useEffect, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { ChangePassword } from "@/features/account/PersonalAccount";
import { WebAccountContext } from "@/features/account/shared";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatAppError, getSecurityStatus } from "@/lib/ipc";
import {
  hasWebSession, logoutWeb, readWebSession, setWebSession, SESSION_ENDED,
  VAULT_LOCKED, VAULT_QUICK_LOCKED, watchWebSession, webPost, type WebSessionUser, type WebUser,
} from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { LoginForm } from "./ServerLogin";

const screen = "cn-auth-screen grid h-full place-items-center overflow-y-auto bg-[var(--cn-bg-app)] p-5";

export function WebSession({ children }: { children: React.ReactNode }) {
  const [user, setUser] = useState<WebUser | null>();
  const [error, setError] = useState("");

  const open = (session: WebSessionUser | null) => {
    setWebSession(session);
    setUser(session);
    setError("");
  };

  useEffect(() => {
    let active = true;
    const reset = () => {
      active = false;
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
    void readWebSession()
      .then((session) => { if (active) open(session); })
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

  if (user === undefined) {
    return (
      <div className={screen} role="status">
        <CloudNotesLogo size={72} alt="正在连接 CloudNotes" />
      </div>
    );
  }
  if (!user) return <LoginForm onLogin={open} initialError={error} />;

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
            <WebLogoutButton />
          </div>
        </main>
      ) : children}
    </WebAccountContext.Provider>
  );
}

export function WebLogoutButton() {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const logout = async () => {
    setBusy(true);
    try {
      await flushAllEditors();
      await logoutWeb();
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
    const verify = async () => {
      const previous = useSecurityStore.getState().status;
      if (!previous) return;
      try {
        if (!previous.initialized) {
          if (!await hasWebSession() && active) window.dispatchEvent(new Event(SESSION_ENDED));
          return;
        }
        const status = await getSecurityStatus();
        if (!active || previous !== useSecurityStore.getState().status) return;
        // A remote lock may escalate to a deep lock. Never unlock a tab from a poll.
        if (status.lock_state !== "unlocked" && previous.lock_state !== status.lock_state) {
          useSecurityStore.setState({ status, lastLockReason: "web_lock", onboardingActive: false });
        }
      } catch {
        const idle = previous.policy.auto_lock_idle_secs;
        if (idle && Date.now() - lastInput >= idle * 1000) lockLocally();
      }
    };
    const onLock = (event: Event) => {
      lockLocally(event.type === VAULT_QUICK_LOCKED);
      void verify();
    };
    const activity = (event: Event) => {
      if (!event.isTrusted || document.hidden || useSecurityStore.getState().status?.lock_state !== "unlocked") return;
      lastInput = Date.now();
      if (lastInput - lastSent >= 30_000) {
        lastSent = lastInput;
        void webPost("activity").catch(() => {});
      }
    };
    const events = ["pointerdown", "keydown", "input", "wheel", "touchmove"];
    for (const name of events) window.addEventListener(name, activity, { passive: true, capture: true });
    const timer = window.setInterval(verify, 15_000);
    window.addEventListener(VAULT_LOCKED, onLock);
    window.addEventListener(VAULT_QUICK_LOCKED, onLock);
    window.addEventListener("pageshow", verify);
    window.addEventListener("focus", verify);
    document.addEventListener("visibilitychange", verify);
    return () => {
      active = false;
      window.clearInterval(timer);
      for (const name of events) window.removeEventListener(name, activity, true);
      window.removeEventListener(VAULT_LOCKED, onLock);
      window.removeEventListener(VAULT_QUICK_LOCKED, onLock);
      window.removeEventListener("pageshow", verify);
      window.removeEventListener("focus", verify);
      document.removeEventListener("visibilitychange", verify);
    };
  }, [web]);
}
