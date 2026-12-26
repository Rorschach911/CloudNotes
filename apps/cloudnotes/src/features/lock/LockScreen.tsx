import { SwitchConnection } from "@/features/connection/ConnectionGate";
import type { QuickCaptureTarget } from "@cloudnotes/shared-types";
import { Badge, Button, Input, useToast } from "@cloudnotes/ui";
import {
  AlertTriangle,
  Clock,
  Fingerprint,
  KeyRound,
  Lock,
  Send,
  ShieldAlert,
  Sparkles,
  Unlock,
} from "lucide-react";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { authenticatorStatus, formatAppError, loginChallenge, quickCaptureAppend } from "@/lib/ipc";
import { validPassword, passwordRule, validPin } from "@/lib/password";
import { AppearanceMenu } from "./AppearanceMenu";
import { MathChallenge } from "./MathChallenge";
import { WebLogoutButton } from "./WebSession";
import { useSecurityStore } from "@/stores/securityStore";

type UnlockMode = "pin" | "password" | "recovery";

export function LockScreen() {
  const { pushToast } = useToast();
  const status = useSecurityStore((s) => s.status);
  const loading = useSecurityStore((s) => s.loading);
  const storeError = useSecurityStore((s) => s.error);
  const unlockPin = useSecurityStore((s) => s.unlockPin);
  const unlockPassword = useSecurityStore((s) => s.unlockPassword);
  const unlockBiometric = useSecurityStore((s) => s.unlockBiometric);
  const unlockRecovery = useSecurityStore((s) => s.unlockRecovery);
  const clearError = useSecurityStore((s) => s.clearError);

  const isTauri = useSecurityStore((s) => s.isTauri);
  const policy = status?.policy;
  const mustUseMaster = Boolean(
    !status?.pin_enabled ||
      status?.pin_disabled_require_master ||
      (status?.lock_state === "deep_locked" && (!isTauri || !policy?.keychain_enabled)),
  );

  const [mode, setMode] = useState<UnlockMode>(mustUseMaster ? "password" : "pin");
  const [shakeKey, setShakeKey] = useState(0);
  const [localError, setLocalError] = useState<string | null>(null);

  // PIN digit boxes state
  const pinLen = status?.pin_format === "digits4" ? 4 : 6;
  const isDigitPin = status?.pin_format !== "alphanumeric";
  const [pinDigits, setPinDigits] = useState<string[]>(() => Array(pinLen).fill(""));
  const [alphaPin, setAlphaPin] = useState("");
  const digitRefs = useRef<Array<HTMLInputElement | null>>([]);

  // Master password state
  const [masterPassword, setMasterPassword] = useState("");

  // Recovery kit state
  const [mnemonicInput, setMnemonicInput] = useState("");
  const [newMasterPassword, setNewMasterPassword] = useState("");
  const [newPin, setNewPin] = useState("");
  const [challenge, setChallenge] = useState<{ id: string; image: string } | null>(null);
  const [answer, setAnswer] = useState("");
  const [code, setCode] = useState("");
  const [bound, setBound] = useState(false);
  const requestId = useRef(0);
  const refreshChallenge = useCallback(async () => {
    if (!isTauri) return;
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
  }, [isTauri]);

  useEffect(() => {
    void refreshChallenge();
    return () => { requestId.current++; };
  }, [refreshChallenge]);

  const verification = challenge ? { id: challenge.id, answer, code } : undefined;
  const canSubmit = !isTauri || Boolean(challenge && answer.trim() && (
    !bound || mode === "recovery" || validPin(code)
  ));
  const verificationFields = isTauri && (
    <div className="space-y-3">
      <MathChallenge image={challenge?.image ?? ""} answer={answer} onAnswer={setAnswer}
        onRefresh={() => void refreshChallenge()} disabled={loading} />
      {bound && (mode === "recovery" ? (
        <p className="text-xs text-[var(--cn-warning)]">恢复成功后将解除本机 Authenticator 绑定，请重新绑定。</p>
      ) : (
        <Input label="Authenticator 动态验证码" inputMode="numeric" maxLength={6}
          autoComplete="one-time-code" placeholder="6 位数字" value={code}
          onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} />
      ))}
    </div>
  );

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
    if (mustUseMaster && mode === "pin") {
      setMode("password");
    }
  }, [mustUseMaster, mode]);

  useEffect(() => {
    setPinDigits(Array(pinLen).fill(""));
  }, [pinLen]);

  useEffect(() => {
    if (mode === "pin" && isDigitPin && !mustUseMaster) {
      digitRefs.current[0]?.focus();
    }
  }, [mode, isDigitPin, mustUseMaster]);

  const triggerShake = () => setShakeKey((k) => k + 1);

  const submitPinCode = async (pinValue: string) => {
    if (lockoutRemaining > 0 || !canSubmit || loading) return;
    setLocalError(null);
    clearError();
    try {
      await unlockPin(pinValue, verification);
    } catch (err) {
      void refreshChallenge();
      setLocalError(formatAppError(err));
      triggerShake();
      setPinDigits(Array(pinLen).fill(""));
      setAlphaPin("");
      setTimeout(() => digitRefs.current[0]?.focus(), 60);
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
      if (chars.length >= pinLen && !isTauri) {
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
    } else if (!isTauri && next.every((d) => d.length === 1)) {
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

  const handlePasswordSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!masterPassword || !canSubmit || loading) return;
    setLocalError(null);
    clearError();
    try {
      await unlockPassword(masterPassword, verification);
      setMasterPassword("");
    } catch (err) {
      void refreshChallenge();
      setLocalError(formatAppError(err));
      triggerShake();
    }
  };

  const handleBiometricClick = async () => {
    setLocalError(null);
    clearError();
    try {
      await unlockBiometric("使用系统生物识别解锁 CloudNotes", verification);
    } catch (err) {
      void refreshChallenge();
      setLocalError(formatAppError(err));
    }
  };

  const handleRecoverySubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setLocalError(null);
    clearError();

    const words = mnemonicInput
      .trim()
      .split(/[\s,，、\n\r\t]+/)
      .map((w) => w.replace(/^\d+\.?/, "").trim().toLowerCase())
      .filter(Boolean);

    if (words.length !== 24) {
      setLocalError(`需要 24 个 BIP-39 英文恢复词，当前识别到 ${words.length} 个。`);
      return;
    }
    if (!canSubmit || loading) return;
    if (newPin && !validPin(newPin)) {
      setLocalError("PIN 必须为 6 位数字。");
      return;
    }
    if (!validPassword(newMasterPassword)) {
      setLocalError(passwordRule);
      return;
    }

    try {
      await unlockRecovery({
        mnemonic_words: words,
        new_master_password: newMasterPassword,
        new_pin: newPin || null,
        new_pin_format: newPin ? "digits6" : null,
      }, verification);
      pushToast({
        title: "恢复套件验证成功",
        description: "已重置主密码并解锁您的加密工作空间。",
        variant: "success",
      });
    } catch (err) {
      void refreshChallenge();
      setLocalError(formatAppError(err));
      triggerShake();
    }
  };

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
        key={shakeKey}
        className={`cn-auth-card relative my-auto w-full max-w-md shrink-0 rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-6 shadow-xl sm:p-7 ${
          shakeKey > 0 ? "cn-animate-shake" : ""
        }`}
      >
        <div className="absolute right-4 top-4"><AppearanceMenu /></div>
        {/* Top lock badge */}
        <div className="mb-5 flex flex-col items-center text-center">
          <CloudNotesLogo size={72} />
          <h1 className="mt-2 mb-0 text-lg font-semibold text-[var(--cn-text-primary)]">
            CloudNotes 已锁定
          </h1>
          <div className="mt-1.5 flex items-center gap-2">
            <Badge
              variant={status?.lock_state === "deep_locked" ? "warning" : "accent"}
              size="sm"
            >
              <Lock size={11} aria-hidden />
              {!isTauri ? "请解锁服务器保险库" : status?.lock_state === "deep_locked" ? "深度锁定（密钥已清空）" : "快速锁定"}
            </Badge>
            {status?.pin_enabled && !status.pin_disabled_require_master && (status.failed_pin_attempts ?? 0) > 0 && (
              <Badge variant="danger" size="sm">
                剩余尝试 {remainingAttempts} 次
              </Badge>
            )}
          </div>
        </div>

        {/* Stepped Lockout Cooldown Banner */}
        {lockoutRemaining > 0 && (
          <div className="mb-4 flex items-center gap-2.5 rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] px-3 py-2.5 text-xs text-[var(--cn-text-primary)]">
            <Clock size={16} className="shrink-0 text-[var(--cn-warning)]" />
            <span>
              多次验证失败已触发阶梯安全冷却，请等待{" "}
              <strong className="font-mono text-sm">{lockoutRemaining}</strong> 秒后重试。
            </span>
          </div>
        )}

        {/* PIN Disabled Warning */}
        {status?.pin_disabled_require_master && (
          <div className="mb-4 flex items-start gap-2.5 rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2.5 text-xs text-[var(--cn-danger)]">
            <ShieldAlert size={16} className="mt-0.5 shrink-0" />
            <span>
              PIN 连续输错 10 次已被暂时禁用，请使用主密码或 24 词恢复套件解锁。
            </span>
          </div>
        )}

        {/* Error Display */}
        {errorBanner && (
          <div className="mb-4 flex items-start gap-2 rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2 text-xs text-[var(--cn-danger)]">
            <AlertTriangle size={14} className="mt-0.5 shrink-0" />
            <span>{errorBanner}</span>
          </div>
        )}

        {/* PIN Unlock Mode */}
        {mode === "pin" && !mustUseMaster && (
          <div className="space-y-4">
            {isDigitPin ? (
              <div>
                <div className="mb-2 text-center text-xs text-[var(--cn-text-secondary)]">
                  请输入 {pinLen} 位数字 PIN{!isTauri && "（输入完成自动解锁）"}
                </div>
                <div className="flex justify-center gap-1.5 sm:gap-2.5">
                  {pinDigits.map((digit, idx) => (
                    <input
                      key={idx}
                      ref={(el) => {
                        digitRefs.current[idx] = el;
                      }}
                      type="password"
                      inputMode="numeric"
                      autoComplete="off"
                      disabled={loading || lockoutRemaining > 0}
                      value={digit}
                      onChange={(e) => handleDigitChange(idx, e.target.value)}
                      onKeyDown={(e) => handleDigitKeyDown(idx, e)}
                      aria-label={`PIN 第 ${idx + 1} 位`}
                      className="h-12 w-9 min-w-0 rounded-xl sm:w-11 border border-[var(--cn-border-strong)] bg-[var(--cn-bg-elevated)] text-center font-mono text-xl font-bold text-[var(--cn-text-primary)] outline-none transition-all focus:border-[var(--cn-accent)] focus:ring-2 focus:ring-[var(--cn-accent-soft)] disabled:opacity-50"
                    />
                  ))}
                </div>
                {isTauri && (
                  <form className="mt-4 space-y-3" onSubmit={(e) => {
                    e.preventDefault();
                    if (pinDigits.every(Boolean)) void submitPinCode(pinDigits.join(""));
                  }}>
                    {verificationFields}
                    <Button type="submit" variant="primary" className="w-full" loading={loading}
                      disabled={!pinDigits.every(Boolean) || !canSubmit || lockoutRemaining > 0}>
                      使用 PIN 解锁
                    </Button>
                  </form>
                )}
              </div>
            ) : (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  if (alphaPin) void submitPinCode(alphaPin);
                }}
                className="space-y-3"
              >
                <Input
                  label="输入混合 PIN"
                  type="password"
                  value={alphaPin}
                  disabled={loading || lockoutRemaining > 0}
                  onChange={(e) => setAlphaPin(e.target.value)}
                  placeholder="输入您的 PIN"
                  autoFocus
                />
                {verificationFields}
                <Button
                  type="submit"
                  variant="primary"
                  size="lg"
                  className="w-full"
                  loading={loading}
                  disabled={!canSubmit || !alphaPin || lockoutRemaining > 0}
                  leftIcon={<Unlock size={16} />}
                >
                  解锁
                </Button>
              </form>
            )}

            {isTauri && status?.biometric_available && policy?.biometric_enabled && (
              <Button
                variant="secondary"
                size="md"
                className="w-full"
                loading={loading}
                disabled={!canSubmit || lockoutRemaining > 0}
                leftIcon={<Fingerprint size={17} />}
                onClick={() => void handleBiometricClick()}
              >
                使用 Windows Hello / 生物识别解锁
              </Button>
            )}

            <div className="flex items-center justify-between pt-1 text-xs">
              <button
                type="button"
                className="cursor-pointer border-0 bg-transparent text-[var(--cn-accent)] hover:underline"
                onClick={() => {
                  setLocalError(null);
                  clearError();
                  setMode("password");
                }}
              >
                使用主密码解锁
              </button>
              <button
                type="button"
                className="cursor-pointer border-0 bg-transparent text-[var(--cn-text-muted)] hover:text-[var(--cn-text-primary)]"
                onClick={() => {
                  setLocalError(null);
                  clearError();
                  setMode("recovery");
                }}
              >
                忘记 PIN / 24 词恢复
              </button>
            </div>
          </div>
        )}

        {/* Master Password Unlock Mode */}
        {mode === "password" && (
          <form onSubmit={(e) => void handlePasswordSubmit(e)} className="space-y-3.5">
            <Input
              label="主密码 (Master Password)"
              type="password"
              value={masterPassword}
              disabled={loading || lockoutRemaining > 0}
              onChange={(e) => setMasterPassword(e.target.value)}
              placeholder={isTauri ? "输入主密码以解封本地加密密钥" : "输入保险库主密码"}
              leftIcon={<KeyRound size={15} />}
              autoFocus
            />
            {verificationFields}

            <Button
              type="submit"
              variant="primary"
              size="lg"
              className="w-full"
              loading={loading}
              disabled={!canSubmit || !masterPassword || lockoutRemaining > 0}
              leftIcon={<Unlock size={16} />}
            >
              使用主密码解锁
            </Button>

            {isTauri && status?.biometric_available && policy?.biometric_enabled && (
              <Button
                variant="secondary"
                size="md"
                className="w-full"
                loading={loading}
                disabled={!canSubmit || lockoutRemaining > 0}
                leftIcon={<Fingerprint size={17} />}
                onClick={() => void handleBiometricClick()}
              >
                使用生物识别解锁
              </Button>
            )}

            <div className="flex items-center justify-between pt-1 text-xs">
              {!mustUseMaster ? (
                <button
                  type="button"
                  className="cursor-pointer border-0 bg-transparent text-[var(--cn-accent)] hover:underline"
                  onClick={() => {
                    setLocalError(null);
                    clearError();
                    setMode("pin");
                  }}
                >
                  返回 PIN 解锁
                </button>
              ) : (
                <span />
              )}
              <button
                type="button"
                className="cursor-pointer border-0 bg-transparent text-[var(--cn-text-muted)] hover:text-[var(--cn-text-primary)]"
                onClick={() => {
                  setLocalError(null);
                  clearError();
                  setMode("recovery");
                }}
              >
                忘记密码？使用 24 词恢复套件
              </button>
            </div>
          </form>
        )}

        {/* 24-word Recovery Kit Reset Flow */}
        {mode === "recovery" && (
          <form onSubmit={(e) => void handleRecoverySubmit(e)} className="space-y-3">
            <div>
              <label className="mb-1 block text-xs font-medium text-[var(--cn-text-secondary)]">
                粘贴或输入 24 个 BIP-39 恢复词（空格或换行分隔）
              </label>
              <textarea
                rows={4}
                value={mnemonicInput}
                onChange={(e) => setMnemonicInput(e.target.value)}
                placeholder="word1 word2 word3 ... word24"
                className="w-full rounded-lg border border-[var(--cn-border-strong)] bg-[var(--cn-bg-elevated)] p-2.5 font-mono text-xs text-[var(--cn-text-primary)] outline-none focus:border-[var(--cn-accent)]"
              />
            </div>

            <Input
              label="设置新主密码"
              type="password"
              value={newMasterPassword}
              onChange={(e) => setNewMasterPassword(e.target.value)}
              placeholder="至少 12 个字符"
            />
            <p className="text-xs text-[var(--cn-text-secondary)]">{passwordRule}</p>
            <Input
              label="新 PIN（可选）"
              type="password"
              inputMode="numeric"
              maxLength={6}
              value={newPin}
              onChange={(e) => setNewPin(e.target.value)}
              placeholder="6 位数字，留空则不设置"
            />
            {verificationFields}

            <div className="flex items-center justify-between pt-2">
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setLocalError(null);
                  clearError();
                  setMode(mustUseMaster ? "password" : "pin");
                }}
              >
                返回解锁
              </Button>
              <Button type="submit" variant="primary" size="md" loading={loading} disabled={!canSubmit}>
                验证恢复套件并重置密码
              </Button>
            </div>
          </form>
        )}
        <SwitchConnection />
        {!isTauri && <div className="mt-4 border-t border-[var(--cn-border)] pt-3"><WebLogoutButton /></div>}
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
