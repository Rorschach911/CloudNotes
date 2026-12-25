import { Button, Input } from "@cloudnotes/ui";
import { ArrowRight, Cloud, KeyRound, Loader2, LogOut } from "lucide-react";
import React, { useEffect, useState } from "react";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatAppError, getSecurityStatus } from "@/lib/ipc";
import { hasWebSession, logoutWeb, SESSION_ENDED, VAULT_LOCKED, watchWebSession, webPost } from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";

export function WebSession({ children }: { children: React.ReactNode }) {
  const [authenticated, setAuthenticated] = useState<boolean | null>(null);
  const [error, setError] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    const reset = () => {
      setAuthenticated(false);
      setPassword("");
      setError("");
      useSecurityStore.setState(useSecurityStore.getInitialState());
      useWorkspaceStore.getState().clearAllDecryptedState();
      useTabsStore.getState().clearAll();
      useUiStore.getState().closeAllModals();
      useUiStore.getState().setActiveTocHeadings([]);
      useUiStore.getState().setActiveWordStats({ words: 0, chars: 0, blocks: 0 });
    };
    const stopWatching = watchWebSession();
    window.addEventListener(SESSION_ENDED, reset);
    void hasWebSession()
      .then((ok) => { if (active) setAuthenticated(ok); })
      .catch((err) => {
        if (active) {
          setError(formatAppError(err));
          setAuthenticated(false);
        }
      });
    return () => {
      active = false;
      stopWatching();
      window.removeEventListener(SESSION_ENDED, reset);
    };
  }, []);

  if (authenticated) return children;
  if (authenticated === null) {
    return <div className="grid h-full place-items-center"><Loader2 className="animate-spin" /></div>;
  }

  const login = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busy || !password) return;
    setBusy(true);
    setError("");
    try {
      await webPost("login", { password });
      setPassword("");
      if (!await hasWebSession()) {
        throw new Error("无法保存登录会话，请检查浏览器的 Cookie 设置和服务器的 HTTPS 配置。");
      }
      setAuthenticated(true);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <main className="grid h-full place-items-center overflow-y-auto bg-[var(--cn-bg-app)] p-5">
      <form
        className="w-full max-w-sm space-y-5 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-7 shadow-lg"
        onSubmit={login}
      >
        <div className="flex items-center gap-3">
          <div className="grid h-11 w-11 place-items-center rounded-xl bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]">
            <Cloud size={24} />
          </div>
          <div>
            <h1 className="m-0 text-xl font-semibold">CloudNotes</h1>
            <p className="m-0 text-xs text-[var(--cn-text-secondary)]">登录个人笔记服务器</p>
          </div>
        </div>
        <Input
          label="访问口令"
          type="password"
          name="password"
          autoFocus
          autoComplete="current-password"
          required
          leftIcon={<KeyRound size={15} />}
          value={password}
          onChange={(event) => setPassword(event.target.value)}
          placeholder="输入部署时设置的访问口令"
          error={error}
        />
        <Button type="submit" variant="primary" size="lg" className="w-full" loading={busy}
          disabled={!password} rightIcon={<ArrowRight size={16} />}>
          登录
        </Button>
        <p className="m-0 text-xs leading-relaxed text-[var(--cn-text-secondary)]">
          登录后还需使用主密码解锁保险库。服务器会在内存中解密笔记，请仅连接可信服务器。
          {!window.isSecureContext && <strong className="block text-[var(--cn-danger)]">当前连接未加密，建议改用 HTTPS。</strong>}
        </p>
      </form>
    </main>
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
  const unlocked = useSecurityStore((s) => s.status?.lock_state === "unlocked");
  const idleSeconds = useSecurityStore((s) => s.status?.policy.auto_lock_idle_secs);
  useEffect(() => {
    if (!web) return;
    if (!unlocked) {
      const checkSession = () => {
        void hasWebSession().then((ok) => {
          if (!ok) window.dispatchEvent(new Event(SESSION_ENDED));
        }).catch(() => {});
      };
      const timer = window.setInterval(checkSession, 30_000);
      window.addEventListener("focus", checkSession);
      return () => {
        window.clearInterval(timer);
        window.removeEventListener("focus", checkSession);
      };
    }
    let active = true;
    let lastSent = 0;
    let lastInput = Date.now();
    const lockLocally = () => {
      if (!active) return;
      const store = useSecurityStore.getState();
      store.handleLockEvent({ lock_state: "deep_locked", reason: "web_lock", lockout_until: null });
    };
    const verify = async () => {
      try {
        const status = await getSecurityStatus();
        if (status.lock_state !== "unlocked") lockLocally();
      } catch {
        // Also hide the vault if the server cannot be reached during an idle timeout.
        if (idleSeconds && Date.now() - lastInput >= idleSeconds * 1000) lockLocally();
      }
    };
    const activity = (event: Event) => {
      if (!event.isTrusted || document.hidden) return;
      lastInput = Date.now();
      if (lastInput - lastSent >= 30_000) {
        lastSent = lastInput;
        void webPost("activity").catch(() => {});
      }
    };
    const events = ["pointerdown", "keydown", "input", "wheel", "touchmove"];
    for (const name of events) window.addEventListener(name, activity, { passive: true, capture: true });
    const timer = window.setInterval(verify, 15_000);
    window.addEventListener(VAULT_LOCKED, lockLocally);
    window.addEventListener("pageshow", verify);
    window.addEventListener("focus", verify);
    document.addEventListener("visibilitychange", verify);
    return () => {
      active = false;
      window.clearInterval(timer);
      for (const name of events) window.removeEventListener(name, activity, true);
      window.removeEventListener(VAULT_LOCKED, lockLocally);
      window.removeEventListener("pageshow", verify);
      window.removeEventListener("focus", verify);
      document.removeEventListener("visibilitychange", verify);
    };
  }, [web, unlocked, idleSeconds]);
}
