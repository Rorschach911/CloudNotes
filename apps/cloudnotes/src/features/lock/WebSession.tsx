import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { Button, Input, Modal } from "@cloudnotes/ui";
import { ArrowRight, KeyRound, LogOut, UserRound } from "lucide-react";
import React, { useEffect, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { AccountPanel } from "@/features/account/AccountPanel";
import { ChangePassword } from "@/features/account/PersonalAccount";
import { hint, useResource, useWebAccount, WebAccountContext } from "@/features/account/shared";
import { remoteAddress } from "@/lib/connection";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatAppError, getSecurityStatus } from "@/lib/ipc";
import {
  hasWebSession, loginWeb, logoutWeb, readWebSession, setWebSession, SESSION_ENDED,
  VAULT_LOCKED, VAULT_QUICK_LOCKED, watchWebSession, webPost, type WebSessionUser, type WebUser,
} from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { AppearanceMenu } from "./AppearanceMenu";
import { MathChallenge } from "./MathChallenge";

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

function LoginForm({ onLogin, initialError }: { onLogin: (user: WebSessionUser) => void; initialError: string }) {
  const [error, setError] = useState(initialError);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [answer, setAnswer] = useState("");
  const [challenge, setChallenge] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const captcha = useResource<{ id: string; image: string }>("captcha");

  const refresh = () => {
    setAnswer("");
    captcha.setData(undefined);
    void captcha.refresh();
  };
  const login = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busy || (!challenge && !captcha.data)) return;
    setBusy(true);
    setError("");
    try {
      const result = await loginWeb(challenge
        ? { challenge, code: code.trim() }
        : { username: username.trim(), password, captcha_id: captcha.data!.id, answer });
      setPassword("");
      if ("challenge" in result) {
        setChallenge(result.challenge);
      } else {
        onLogin(result);
      }
    } catch (err) {
      setError(formatAppError(err));
      if (!challenge) refresh();
      setCode("");
    } finally {
      setBusy(false);
    }
  };

  return (
    <main className={screen}>
      <form className="cn-auth-card w-full max-w-sm space-y-5 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-6 shadow-lg"
        onSubmit={login}>
        <div className="flex items-center gap-2.5">
          <CloudNotesLogo size={56} />
          <div className="flex-1">
            <h1 className="m-0 text-xl font-semibold">CloudNotes</h1>
            <p className={hint}>{challenge ? "登录二次认证" : "登录个人笔记服务器"}</p>
          </div>
          <AppearanceMenu />
        </div>
        <SwitchConnection />
        {challenge ? (
          <Input label="动态验证码或恢复码" name="code" autoFocus autoComplete="one-time-code"
            autoCapitalize="none" spellCheck={false} value={code} required
            hint="输入 Authenticator 的 6 位动态验证码，或使用一次性恢复码。"
            onChange={(event) => setCode(event.target.value)} />
        ) : (
          <>
            <Input label="用户名" name="username" autoFocus autoComplete="username" required
              autoCapitalize="none" spellCheck={false} leftIcon={<UserRound size={15} />}
              value={username} onChange={(event) => setUsername(event.target.value)} />
            <Input label="登录密码" type="password" name="password" autoComplete="current-password" required
              leftIcon={<KeyRound size={15} />} value={password} onChange={(event) => setPassword(event.target.value)} />
            <MathChallenge image={captcha.data?.image ?? ""} answer={answer} onAnswer={setAnswer}
              onRefresh={() => { setError(""); refresh(); }} disabled={busy || captcha.loading} />
            {captcha.notice}
          </>
        )}
        {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
        <Button type="submit" variant="primary" size="lg" className="w-full" loading={busy}
          disabled={challenge ? !code.trim() : !username.trim() || !password || !answer || !captcha.data}
          rightIcon={<ArrowRight size={16} />}>
          {challenge ? "验证并登录" : "登录"}
        </Button>
        {challenge && <Button variant="ghost" className="w-full" disabled={busy} onClick={() => {
          setChallenge("");
          setCode("");
          setError("");
          refresh();
        }}>返回登录</Button>}
        <p className={hint}>
          账号由管理员创建。登录后还需使用主密码解锁保险库，请仅连接可信服务器。
          {(remoteAddress() ? remoteAddress()?.startsWith("http:") : !window.isSecureContext) && <strong className="block text-[var(--cn-danger)]">当前连接未加密，建议改用 HTTPS。</strong>}
        </p>
      </form>
    </main>
  );
}

export function WebLogoutButton() {
  const { user } = useWebAccount();
  const locked = useSecurityStore((s) => !s.status?.initialized || s.status.lock_state !== "unlocked");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [manage, setManage] = useState(false);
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
      {locked && !user.must_change && (
        <>
          <Button leftIcon={<UserRound size={14} />} size="sm" variant="ghost"
            onClick={() => setManage(true)}>账号管理</Button>
          <Modal title="账号管理" size="xl" open={manage} onClose={() => setManage(false)}>
            <AccountPanel />
          </Modal>
        </>
      )}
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
