import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { OfflineAccess } from "@/features/connection/OfflineAccess";
import { useOffline } from "@/lib/offline";
import type { QuickCaptureTarget } from "@cloudnotes/shared-types";
import { Badge, Button, Input, useToast } from "@cloudnotes/ui";
import {
  AlertTriangle,
  Clock,
  Fingerprint,
  Lock,
  Send,
  ShieldAlert,
  Sparkles,
} from "lucide-react";
import React, { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import {
  biometricLabel,
  getBiometricCapability,
  getBiometricPrefs,
  getRemoteBiometric,
  hasRecentlyReturnedToForeground,
  isBiometricCanceled,
  type BiometricCapability,
  type RemoteBiometricInfo,
} from "@/lib/biometric";
import { nativeShell, remoteAddress } from "@/lib/connection";
import { authenticatorStatus, formatAppError, loginChallenge, quickCaptureAppend } from "@/lib/ipc";
import { validPin, recoveryWords } from "@/lib/password";
import { WebAccountContext } from "@/features/account/shared";
import { NewPinFields, readNewPin } from "./PinFields";
import { AppearanceMenu } from "./AppearanceMenu";
import { MathChallenge } from "./MathChallenge";
import { LogoutButton } from "./WebSession";
import { useBiometricAutoPrompt } from "./useBiometricAutoPrompt";
import { useSecurityStore } from "@/stores/securityStore";

export function LockScreen() {
  const { pushToast } = useToast();
  const status = useSecurityStore((s) => s.status);
  const lockedCache = useOffline(s => s.locked);
  const loading = useSecurityStore((s) => s.loading);
  const storeError = useSecurityStore((s) => s.error);
  const unlockPin = useSecurityStore((s) => s.unlockPin);
  const unlockBiometric = useSecurityStore((s) => s.unlockBiometric);
  const migratePin = useSecurityStore((s) => s.migratePin);
  const recoverPin = useSecurityStore((s) => s.recoverPin);
  const clearError = useSecurityStore((s) => s.clearError);
  const lastLockReason = useSecurityStore((s) => s.lastLockReason);
  const hasUnlockedOnce = useSecurityStore((s) => s.hasUnlockedOnce);
  const isTauri = useSecurityStore((s) => s.isTauri);
  const account = useContext(WebAccountContext)?.user;
  const username = account?.username;
  const policy = status?.policy;
  const [recover, setRecover] = useState(false);
  const disabled = status?.pin_only && status.pin_disabled_require_master;
  const mode = disabled || recover ? "recovery" : status?.pin_only ? "pin" : "migrate";
  const [localError, setLocalError] = useState<string | null>(null);
  const [bioCap, setBioCap] = useState<BiometricCapability | null>(null);
  const [remoteBio, setRemoteBio] = useState<RemoteBiometricInfo | null>(null);
  const address = remoteAddress();

  const pinLen = 6;
  const [pinDigits, setPinDigits] = useState<string[]>(() => Array(pinLen).fill(""));
  const digitRefs = useRef<Array<HTMLInputElement | null>>([]);

  // Only a legacy local vault migration uses the old captcha and optional Authenticator.
  const legacyVerification = mode === "migrate" && isTauri;
  const [challenge, setChallenge] = useState<{ id: string; image: string } | null>(null);
  const [answer, setAnswer] = useState("");
  const [code, setCode] = useState("");
  const [bound, setBound] = useState(false);
  const requestId = useRef(0);
  const refreshChallenge = useCallback(async () => {
    if (!legacyVerification) return;
    const current = ++requestId.current;
    setAnswer("");
    setCode("");
    setChallenge(null);
    try {
      const [image, enabled] = await Promise.all([loginChallenge(), authenticatorStatus()]);
      if (current === requestId.current) {
        setChallenge(image);
        setBound(enabled);
      }
    } catch (err) {
      if (current === requestId.current) setLocalError(formatAppError(err));
    }
  }, [legacyVerification]);

  useEffect(() => {
    void refreshChallenge();
    return () => { requestId.current++; };
  }, [refreshChallenge]);

  const verification = legacyVerification && challenge ? { id: challenge.id, answer, code } : undefined;
  const canSubmit = !legacyVerification || Boolean(challenge && answer && (!bound || validPin(code)));

  // Blind Quick Capture state
  const [blindOpen, setBlindOpen] = useState(false);
  const [blindTarget, setBlindTarget] = useState<QuickCaptureTarget>("inbox");
  const [blindText, setBlindText] = useState("");
  const [blindSubmitting, setBlindSubmitting] = useState(false);

  // Cooldown timer tick
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const timer = window.setInterval(() => {
      setNowSec(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, []);

  const lockoutRemaining = useMemo(() => {
    if (!status?.lockout_until) return 0;
    const untilSec =
      status.lockout_until > 1e12
        ? Math.floor(status.lockout_until / 1000)
        : status.lockout_until;
    return Math.max(0, untilSec - nowSec);
  }, [status?.lockout_until, nowSec]);

  useEffect(() => {
    if (!nativeShell()) return;
    let active = true;
    void Promise.all([
      getBiometricCapability(),
      !isTauri && address ? getRemoteBiometric(address) : Promise.resolve(null),
    ]).then(([cap, info]) => {
      if (!active) return;
      setBioCap(cap);
      setRemoteBio(cap.available ? info : null);
    });
    return () => { active = false; };
  }, [isTauri, address]);

  const canBiometricUnlock = useMemo(() => {
    if (mode !== "pin" || lockoutRemaining > 0 || !bioCap?.available) return false;
    if (isTauri) return Boolean(status?.policy.biometric_enabled);
    if (!address || !remoteBio || !account) return false;
    return remoteBio.user_id === account.id && getBiometricPrefs(address).pinUnlock;
  }, [mode, lockoutRemaining, bioCap, isTauri, status?.policy.biometric_enabled, address, remoteBio, account]);

  const triggerBiometricUnlock = useCallback(async () => {
    if (!canBiometricUnlock || loading) return;
    setLocalError(null);
    clearError();
    try {
      await unlockBiometric();
    } catch (err) {
      if (isBiometricCanceled(err)) {
        window.setTimeout(() => digitRefs.current[0]?.focus(), 60);
        return;
      }
      setLocalError(formatAppError(err));
    }
  }, [canBiometricUnlock, loading, clearError, unlockBiometric]);

  // 仅在冷启动首次进入锁屏，或用户切回前台时刚撞上服务端锁屏的情况下允许挂载即唤起；
  // 运行中空闲自动锁屏、手动锁屏、关闭到托盘等场景绝不在锁屏瞬间弹出，需等待用户再次主动切回窗口或手动点击按钮。
  const allowAutoPromptOnMount =
    (!hasUnlockedOnce && lastLockReason === null) ||
    (lastLockReason === "web_lock_return" && hasRecentlyReturnedToForeground());

  const { markPrompted } = useBiometricAutoPrompt({
    enabled: canBiometricUnlock,
    scope: isTauri ? null : address,
    allowOnMount: allowAutoPromptOnMount,
    onTrigger: triggerBiometricUnlock,
  });

  useEffect(() => {
    if (mode === "pin" && !lockoutRemaining) digitRefs.current[0]?.focus();
  }, [mode, lockoutRemaining]);

  function switchRecovery(enable: boolean) {
    setRecover(enable);
    setLocalError(null);
    setPinDigits(Array(pinLen).fill(""));
    setChallenge(null);
    setCode("");
    setAnswer("");
    clearError();
  }

  const submitPinCode = async (pin: string) => {
    if (lockoutRemaining > 0 || loading || !validPin(pin)) return;
    setLocalError(null);
    try {
      await unlockPin(pin);
    } catch {
      // The store reports the failure and refreshes lockout counters.
      setPinDigits(Array(pinLen).fill(""));
      window.setTimeout(() => digitRefs.current[0]?.focus(), 60);
    }
  };

  const handleDigitChange = (idx: number, raw: string) => {
    if (lockoutRemaining > 0 || loading) return;
    const digitsOnly = raw.replace(/\D/g, "");
    if (!digitsOnly) {
      const next = [...pinDigits];
      next[idx] = "";
      setPinDigits(next);
      return;
    }

    // Handle paste of multiple digits
    if (digitsOnly.length > 1) {
      const chars = digitsOnly.slice(0, pinLen).split("");
      const next = Array(pinLen)
        .fill("")
        .map((_, i) => chars[i] ?? "");
      setPinDigits(next);
      if (chars.length >= pinLen) {
        void submitPinCode(next.join(""));
      } else {
        digitRefs.current[chars.length]?.focus();
      }
      return;
    }

    const next = [...pinDigits];
    next[idx] = digitsOnly[0];
    setPinDigits(next);

    if (idx < pinLen - 1) {
      digitRefs.current[idx + 1]?.focus();
    } else if (next.every((d) => d.length === 1)) {
      void submitPinCode(next.join(""));
    }
  };

  const handleDigitKeyDown = (idx: number, e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Backspace" && !pinDigits[idx] && idx > 0) {
      e.preventDefault();
      const next = [...pinDigits];
      next[idx - 1] = "";
      setPinDigits(next);
      digitRefs.current[idx - 1]?.focus();
    }
  };

  async function setupPin(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (loading || !canSubmit) return;
    setLocalError(null);
    clearError();
    const data = new FormData(event.currentTarget);
    try {
      const pin = readNewPin(data);
      if (mode === "migrate") {
        try {
          await migratePin({ master_password: String(data.get("master_password")), pin }, verification);
        } catch (error) {
          void refreshChallenge();
          throw error;
        }
      } else {
        const words = recoveryWords(String(data.get("words")));
        if (words.length !== 24) throw new Error(`需要完整的 24 个恢复词，当前识别到 ${words.length} 个。`);
        await recoverPin({ mnemonic_words: words, pin });
      }
      pushToast({ title: mode === "migrate" ? "已改用 PIN 解锁" : "已重设 PIN", variant: "success" });
    } catch (err) {
      setLocalError(formatAppError(err));
    }
  }

  const handleBlindCaptureSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!blindText.trim()) return;
    setBlindSubmitting(true);
    try {
      const res = await quickCaptureAppend({
        workspace_id: status?.active_workspace_id ?? null,
        target: blindTarget,
        text: blindText.trim(),
      });
      setBlindText("");
      pushToast({
        title: res.queued_blind ? "已加密暂存至盲投队列" : "已记录速记",
        description: res.queued_blind
          ? "使用公钥加密落盘，解锁后将自动合并至目标页面。"
          : "内容已写入笔记。",
        variant: "success",
      });
    } catch (err) {
      pushToast({
        title: "盲投速记失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setBlindSubmitting(false);
    }
  };

  const errorBanner = localError || storeError;
  const remainingAttempts = Math.max(0, 10 - (status?.failed_pin_attempts ?? 0));

  return (
    <div
      className="fixed inset-0 z-[100] flex flex-col items-center overflow-y-auto p-4"
      style={{
        background:
          "var(--cn-auth-background, radial-gradient(circle at top, var(--cn-bg-elevated) 0%, var(--cn-bg-app) 72%))",
      }}
    >
      <div
        className="cn-auth-card relative my-auto w-full max-w-md shrink-0 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-4 shadow-xl sm:p-7"
      >
        <div className="absolute right-4 top-4"><AppearanceMenu /></div>
        {/* Top lock badge */}
        <div className="mb-5 flex flex-col items-center text-center">
          <CloudNotesLogo size={72} />
          <h1 className="mt-2 mb-0 text-lg font-semibold text-[var(--cn-text-primary)]">
            {mode === "migrate" ? "升级保险库" : mode === "recovery" ? "重设 PIN" : "CloudNotes 已锁定"}
          </h1>
          {username && <bdi className="mt-1 break-all text-sm text-[var(--cn-text-secondary)]">{username}</bdi>}
          <div className="mt-1.5 flex flex-wrap justify-center gap-2">
            <Badge
              variant={status?.lock_state === "deep_locked" ? "warning" : "accent"}
              size="sm"
            >
              <Lock size={11} aria-hidden />
              {!isTauri ? "请解锁服务器保险库" : status?.lock_state === "deep_locked" ? "深度锁定（密钥已清空）" : "快速锁定"}
            </Badge>
            {mode === "pin" && (status?.failed_pin_attempts ?? 0) > 0 && (
              <Badge variant="danger" size="sm">
                剩余尝试 {remainingAttempts} 次
              </Badge>
            )}
          </div>
        </div>

        {/* Stepped Lockout Cooldown Banner */}
        {mode === "pin" && lockoutRemaining > 0 && (
          <div className="mb-4 flex items-center gap-2.5 rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] px-3 py-2.5 text-xs text-[var(--cn-text-primary)]">
            <Clock size={16} className="shrink-0 text-[var(--cn-warning)]" />
            <span>
              多次验证失败已触发阶梯安全冷却，请等待{" "}
              <strong className="font-mono text-sm">{lockoutRemaining}</strong> 秒后重试。
            </span>
          </div>
        )}

        {/* PIN Disabled Warning */}
        {disabled && (
          <div className="mb-4 flex items-start gap-2.5 rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2.5 text-xs text-[var(--cn-danger)]">
            <ShieldAlert size={16} className="mt-0.5 shrink-0" />
            <span>
              PIN 连续输错 10 次已被禁用，请用完整的 24 词恢复套件重设 PIN。
            </span>
          </div>
        )}

        {/* Error Display */}
        {errorBanner && (
          <div className="mb-4 flex items-start gap-2 rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2 text-xs text-[var(--cn-danger)]">
            <AlertTriangle size={14} className="mt-0.5 shrink-0" />
            <span role="alert">{errorBanner}</span>
          </div>
        )}

        {mode === "pin" ? (
          <div className="space-y-4">
            <p className="text-center text-xs text-[var(--cn-text-secondary)]">
              {canBiometricUnlock
                ? `可使用${biometricLabel(bioCap)}或输入 6 位数字 PIN 解锁`
                : "输入 6 位数字 PIN 后自动解锁"}
              {!isTauri && <span className="mt-1 block">旧版升级或重置登录凭据后，首次登录需验证一次 PIN。</span>}
            </p>
            <div className="flex justify-center gap-1.5 sm:gap-2.5">
              {pinDigits.map((digit, idx) => (
                <input
                  key={idx}
                  ref={(el) => { digitRefs.current[idx] = el; }}
                  type="password"
                  inputMode="numeric"
                  autoComplete="off"
                  disabled={loading || lockoutRemaining > 0}
                  value={digit}
                  onFocus={(e) => e.target.select()}
                  onChange={(e) => handleDigitChange(idx, e.target.value)}
                  onKeyDown={(e) => handleDigitKeyDown(idx, e)}
                  aria-label={`PIN 第 ${idx + 1} 位`}
                  className="h-12 w-9 min-w-0 rounded-xl sm:w-11 border border-[var(--cn-border-strong)] bg-[var(--cn-bg-elevated)] text-center font-mono text-xl font-bold outline-none focus:border-[var(--cn-accent)] focus:ring-2 focus:ring-[var(--cn-accent-soft)] disabled:opacity-50"
                />
              ))}
            </div>
            {canBiometricUnlock && (
              <Button
                type="button"
                variant="primary"
                size="lg"
                className="w-full"
                loading={loading}
                leftIcon={<Fingerprint size={18} />}
                onClick={() => {
                  markPrompted();
                  void triggerBiometricUnlock();
                }}
              >
                使用{biometricLabel(bioCap)}解锁
              </Button>
            )}
            <Button variant="ghost" disabled={loading} className="w-full" onClick={() => switchRecovery(true)}>
              忘记 PIN？使用 24 词恢复套件
            </Button>
          </div>
        ) : (
          <form key={mode} onSubmit={setupPin}>
            <fieldset className="min-w-0 space-y-3" disabled={loading}>
              {mode === "migrate" ? (
                <>
                  <p className="text-xs leading-relaxed text-[var(--cn-text-secondary)]">
                    此保险库由旧版创建。验证原主密码并设置 6 位 PIN 后，今后只需 PIN 即可解锁。请继续保管原有的 24 词恢复套件。
                  </p>
                  <Input label="旧版保险库主密码" name="master_password" type="password"
                    autoFocus autoComplete="current-password" required />
                  {legacyVerification && (
                    <>
                      <MathChallenge image={challenge?.image ?? ""} answer={answer} onAnswer={setAnswer}
                        onRefresh={() => void refreshChallenge()} disabled={loading} />
                      {bound && <Input label="Authenticator 动态验证码" inputMode="numeric" maxLength={6}
                        autoComplete="one-time-code" placeholder="6 位数字" required value={code}
                        onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} />}
                    </>
                  )}
                </>
              ) : (
                <Input label="完整的 24 词恢复套件" type="password" name="words" autoComplete="off"
                  autoFocus autoCapitalize="none" spellCheck={false} required
                  hint="按原顺序输入全部 24 个单词，以空格分隔。" />
              )}
              <NewPinFields />
              <Button type="submit" className="w-full" variant="primary" loading={loading} disabled={!canSubmit}>
                {mode === "migrate" ? "验证并升级为 PIN 解锁" : "验证恢复词并重设 PIN"}
              </Button>
              {!disabled && (
                <Button variant="ghost" className="w-full" onClick={() => switchRecovery(!recover)}>
                  {recover ? "返回解锁" : "改用 24 词恢复套件"}
                </Button>
              )}
            </fieldset>
          </form>
        )}
        {lockedCache && <OfflineAccess profile={lockedCache} disabled={loading} />}
        <SwitchConnection />
        {!isTauri && <div className="mt-4 border-t border-[var(--cn-border)] pt-3"><LogoutButton /></div>}
      </div>

      {/* Blind Quick Capture Box when enabled by security policy */}
      {isTauri && policy?.blind_quick_capture_when_locked && (
        <div className="mt-4 my-auto w-full max-w-md shrink-0 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-4 shadow-md">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2 text-xs font-semibold text-[var(--cn-text-primary)]">
              <Sparkles size={15} className="text-[var(--cn-accent)]" />
              锁屏盲投速记（零明文公钥加密）
            </div>
            <button
              type="button"
              className="cursor-pointer border-0 bg-transparent text-xs text-[var(--cn-accent)]"
              onClick={() => setBlindOpen((v) => !v)}
            >
              {blindOpen ? "收起" : "展开记录"}
            </button>
          </div>

          {blindOpen && (
            <form onSubmit={(e) => void handleBlindCaptureSubmit(e)} className="mt-3 space-y-2.5">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setBlindTarget("inbox")}
                  className={`rounded-md px-2.5 py-1 text-xs font-medium ${
                    blindTarget === "inbox"
                      ? "bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                      : "bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)]"
                  }`}
                >
                  收件箱
                </button>
                <button
                  type="button"
                  onClick={() => setBlindTarget("daily_note")}
                  className={`rounded-md px-2.5 py-1 text-xs font-medium ${
                    blindTarget === "daily_note"
                      ? "bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                      : "bg-[var(--cn-bg-elevated)] text-[var(--cn-text-secondary)]"
                  }`}
                >
                  每日笔记
                </button>
              </div>
              <textarea
                rows={3}
                value={blindText}
                onChange={(e) => setBlindText(e.target.value)}
                placeholder="记录灵感或待办，无需解锁即可加密入队..."
                className="w-full rounded-lg border border-[var(--cn-border-strong)] bg-[var(--cn-bg-elevated)] p-2.5 text-xs text-[var(--cn-text-primary)] outline-none focus:border-[var(--cn-accent)]"
              />
              <div className="flex justify-end">
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  loading={blindSubmitting}
                  disabled={!blindText.trim()}
                  leftIcon={<Send size={13} />}
                >
                  盲投加密保存
                </Button>
              </div>
            </form>
          )}
        </div>
      )}
    </div>
  );
}
