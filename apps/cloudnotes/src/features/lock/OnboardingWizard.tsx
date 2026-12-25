import type { PinFormat } from "@cloudnotes/shared-types";
import { Badge, Button, Input, useToast } from "@cloudnotes/ui";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Check,
  CheckCircle2,
  Copy,
  Eye,
  EyeOff,
  Fingerprint,
  KeyRound,
  Lock,
  Printer,
  ShieldCheck,
} from "lucide-react";
import React, { useMemo, useState } from "react";
import { evaluatePasswordStrength } from "@/lib/format";
import { formatAppError } from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";

type WizardStep = 1 | 2 | 3 | 4;

function pickThreeDistinctIndices(total: number): number[] {
  const max = Math.max(3, total);
  const picked = new Set<number>();
  while (picked.size < 3) {
    picked.add(Math.floor(Math.random() * max));
  }
  return Array.from(picked).sort((a, b) => a - b);
}

export function OnboardingWizard() {
  const { pushToast } = useToast();
  const status = useSecurityStore((s) => s.status);
  const isTauri = useSecurityStore((s) => s.isTauri);
  const initMaster = useSecurityStore((s) => s.initMaster);
  const updatePolicy = useSecurityStore((s) => s.updatePolicy);
  const completeOnboarding = useSecurityStore((s) => s.completeOnboarding);

  const [step, setStep] = useState<WizardStep>(1);

  // Step 1 state
  const [workspaceName, setWorkspaceName] = useState("个人知识库");
  const [masterPassword, setMasterPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [step1Loading, setStep1Loading] = useState(false);
  const [step1Error, setStep1Error] = useState<string | null>(null);

  // Step 2 state
  const [recoveryWords, setRecoveryWords] = useState<string[]>([]);
  const [backedUpConfirmed, setBackedUpConfirmed] = useState(false);
  const [copiedWords, setCopiedWords] = useState(false);

  // Step 3 state
  const [challengeIndices, setChallengeIndices] = useState<number[]>([2, 11, 19]);
  const [challengeAnswers, setChallengeAnswers] = useState<Record<number, string>>({});
  const [step3Error, setStep3Error] = useState<string | null>(null);

  // Step 4 state
  const [enablePin, setEnablePin] = useState(true);
  const [pinFormat, setPinFormat] = useState<PinFormat>("digits6");
  const [pinCode, setPinCode] = useState("");
  const [pinConfirm, setPinConfirm] = useState("");
  const [enableBiometric, setEnableBiometric] = useState(false);
  const [enableKeychain, setEnableKeychain] = useState(true);
  const [step4Loading, setStep4Loading] = useState(false);
  const [step4Error, setStep4Error] = useState<string | null>(null);

  const strength = useMemo(() => evaluatePasswordStrength(masterPassword), [masterPassword]);

  const handleStep1Submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setStep1Error(null);

    if (masterPassword.length < 8) {
      setStep1Error("主密码长度至少需要 8 位字符。");
      return;
    }
    if (masterPassword !== confirmPassword) {
      setStep1Error("两次输入的主密码不一致。");
      return;
    }

    setStep1Loading(true);
    try {
      const res = await initMaster({
        master_password: masterPassword,
        pin_code: null,
        pin_format: null,
        enable_biometric: false,
        enable_keychain: isTauri,
        initial_workspace_name: workspaceName.trim() || "个人知识库",
      });
      if (!isTauri) {
        setMasterPassword("");
        setConfirmPassword("");
      }
      setRecoveryWords(res.recovery_words);
      setChallengeIndices(pickThreeDistinctIndices(res.recovery_words.length));
      setChallengeAnswers({});
      setStep(2);
    } catch (err) {
      setStep1Error(formatAppError(err));
    } finally {
      setStep1Loading(false);
    }
  };

  const handleCopyRecoveryWords = async () => {
    const formatted = recoveryWords.map((w, idx) => `${idx + 1}. ${w}`).join("  ");
    try {
      await navigator.clipboard.writeText(formatted);
      setCopiedWords(true);
      pushToast({
        title: "已复制 24 词恢复套件",
        description: "请将其转移至离线安全位置后及时清空剪贴板。",
        variant: "success",
      });
      setTimeout(() => setCopiedWords(false), 2500);
    } catch {
      pushToast({ title: "复制失败，请手动抄写恢复词", variant: "warning" });
    }
  };

  const handlePrintRecoveryCard = () => {
    window.print();
  };

  const handleVerifyStep3 = (e: React.FormEvent) => {
    e.preventDefault();
    setStep3Error(null);

    for (const idx of challengeIndices) {
      const expected = (recoveryWords[idx] || "").trim().toLowerCase();
      const actual = (challengeAnswers[idx] || "").trim().toLowerCase();
      if (!actual || actual !== expected) {
        setStep3Error(`第 #${idx + 1} 个恢复词校验未通过，请核对您的备份。`);
        return;
      }
    }

    if (isTauri) setStep(4);
    else completeOnboarding();
  };

  const handleFinishStep4 = async (e: React.FormEvent) => {
    e.preventDefault();
    setStep4Error(null);

    if (enablePin) {
      if (pinFormat === "digits4" && !/^\d{4}$/.test(pinCode)) {
        setStep4Error("4 位数字 PIN 必须为 4 位纯数字。");
        return;
      }
      if (pinFormat === "digits6" && !/^\d{6}$/.test(pinCode)) {
        setStep4Error("6 位数字 PIN 必须为 6 位纯数字。");
        return;
      }
      if (pinFormat === "alphanumeric" && pinCode.length < 4) {
        setStep4Error("字母数字混合 PIN 至少需要 4 位。");
        return;
      }
      if (pinCode !== pinConfirm) {
        setStep4Error("两次输入的 PIN 不一致。");
        return;
      }
    }

    setStep4Loading(true);
    try {
      const basePolicy = status?.policy ?? {
        pin_enabled: false,
        pin_format: "digits6" as PinFormat,
        auto_lock_idle_secs: 300,
        deep_lock_grace_secs: 900,
        lock_on_startup: true,
        lock_on_minimize: false,
        lock_on_system_sleep: true,
        immediate_deep_lock: false,
        clear_clipboard_on_lock: true,
        exclude_from_capture: false,
        blind_quick_capture_when_locked: false,
        biometric_enabled: false,
        keychain_enabled: true,
        mobile_background_grace_secs: 30,
        android_flag_secure: true,
      };

      await updatePolicy({
        new_pin: enablePin ? pinCode : null,
        clear_pin: !enablePin,
        current_master_password: masterPassword,
        policy: {
          ...basePolicy,
          pin_enabled: enablePin,
          pin_format: pinFormat,
          biometric_enabled: Boolean(status?.biometric_available && enableBiometric),
          keychain_enabled: enableKeychain,
        },
      });

      // Clear plaintext password from component state before entering workspace
      setMasterPassword("");
      setConfirmPassword("");
      setPinCode("");
      setPinConfirm("");
      setRecoveryWords([]);

      pushToast({
        title: "零知识加密底座初始化完成",
        description: "欢迎使用 CloudNotes！您的所有笔记和附件均采用全库端到端加密。",
        variant: "success",
      });
      completeOnboarding();
    } catch (err) {
      setStep4Error(formatAppError(err));
    } finally {
      setStep4Loading(false);
    }
  };

  const stepLabels: { id: WizardStep; title: string }[] = [
    { id: 1, title: "设置主密码" },
    { id: 2, title: "备份恢复套件" },
    { id: 3, title: "核验恢复词" },
    ...(isTauri ? [{ id: 4 as const, title: "PIN 与生物识别" }] : []),
  ];

  return (
    <div className="h-full w-full overflow-y-auto bg-[var(--cn-bg-app)]">
      {/* Dedicated printable 24-word BIP-39 Recovery Card */}
      {recoveryWords.length > 0 && (
        <div className="cn-print-only p-8">
          <div className="cn-recovery-print-card">
            <div className="mb-4 flex items-center justify-between border-b border-gray-300 pb-3">
              <div>
                <h1 className="text-xl font-bold text-gray-900">
                  CloudNotes {isTauri ? "零知识加密" : "保险库"}恢复套件 (BIP-39)
                </h1>
                <p className="mt-1 text-xs text-gray-600">
                  请妥善保存在防火/防潮的物理安全位置，切勿拍照上传至公网或分享给任何人。
                </p>
              </div>
              <div className="text-right text-xs text-gray-500">
                <div>工作空间：{workspaceName || "个人知识库"}</div>
                <div>生成日期：{new Date().toLocaleDateString()}</div>
              </div>
            </div>
            <div className="grid grid-cols-4 gap-3 py-4">
              {recoveryWords.map((word, idx) => (
                <div
                  key={idx}
                  className="flex items-center gap-2 rounded border border-gray-300 px-3 py-2 font-mono text-sm"
                >
                  <span className="w-6 text-xs text-gray-500">
                    {String(idx + 1).padStart(2, "0")}.
                  </span>
                  <span className="font-semibold text-gray-900">{word}</span>
                </div>
              ))}
            </div>
            <div className="mt-4 border-t border-gray-300 pt-3 text-xs text-gray-600">
              {isTauri ? "说明：当您忘记主密码或 PIN 时，这 24 个英文助记词是恢复您本地与云端全库加密数据的唯一凭证。" : "忘记主密码时，可使用这 24 个恢复词重设主密码。请单独备份服务器数据。"}
            </div>
          </div>
        </div>
      )}

      {/* Interactive Screen UI */}
      <div className="cn-screen-only flex min-h-full items-center justify-center p-4 sm:p-8">
        <div className="w-full max-w-2xl rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-6 shadow-lg sm:p-8">
          {/* Header */}
          <div className="mb-6 flex items-start justify-between gap-4">
            <div className="flex items-center gap-3">
              <div className="flex h-11 w-11 items-center justify-center rounded-xl bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]">
                <ShieldCheck size={24} />
              </div>
              <div>
                <h1 className="m-0 text-lg font-semibold text-[var(--cn-text-primary)]">
                  初始化 CloudNotes 加密保险库
                </h1>
                <p className="mt-0.5 text-xs text-[var(--cn-text-secondary)]">
                  {isTauri ? "全平台默认零知识加密" : "服务器加密存储"} · SQLCipher + AES-256-GCM
                </p>
              </div>
            </div>
            <Badge variant="accent" size="md">
              步骤 {step} / {stepLabels.length}
            </Badge>
          </div>

          {!isTauri && (
            <div className="mb-5 flex items-start gap-2.5 rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] p-3 text-xs text-[var(--cn-text-primary)]">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-[var(--cn-warning)]" />
              <div>
                请为保险库设置独立于访问口令的主密码。解锁期间，服务器可读取笔记和附件。
              </div>
            </div>
          )}

          {/* Progress Stepper */}
          <div className={`mb-6 grid gap-2 ${isTauri ? "grid-cols-4" : "grid-cols-3"}`}>
            {stepLabels.map((s) => {
              const done = step > s.id;
              const active = step === s.id;
              return (
                <div key={s.id} className="flex flex-col gap-1.5">
                  <div
                    className="h-1.5 w-full rounded-full transition-colors"
                    style={{
                      background: done
                        ? "var(--cn-success)"
                        : active
                          ? "var(--cn-accent)"
                          : "var(--cn-border)",
                    }}
                  />
                  <span
                    className="text-[11px] font-medium"
                    style={{
                      color: active
                        ? "var(--cn-accent)"
                        : done
                          ? "var(--cn-text-primary)"
                          : "var(--cn-text-muted)",
                    }}
                  >
                    {s.id}. {s.title}
                  </span>
                </div>
              );
            })}
          </div>

          {/* STEP 1: Master Password */}
          {step === 1 && (
            <form onSubmit={(e) => void handleStep1Submit(e)} className="space-y-4">
              <Input
                label="初始工作空间名称"
                value={workspaceName}
                onChange={(e) => setWorkspaceName(e.target.value)}
                placeholder="例如：个人知识库 / 工作文档"
              />

              <Input
                label="设置主密码 (Master Password)"
                type={showPassword ? "text" : "password"}
                value={masterPassword}
                onChange={(e) => setMasterPassword(e.target.value)}
                placeholder="至少 8 位，建议包含大小写字母、数字与符号"
                autoComplete="new-password"
                leftIcon={<KeyRound size={15} />}
                rightElement={
                  <button
                    type="button"
                    className="cn-icon-btn cn-icon-btn--xs"
                    onClick={() => setShowPassword((v) => !v)}
                    aria-label={showPassword ? "隐藏密码" : "显示密码"}
                  >
                    {showPassword ? <EyeOff size={15} /> : <Eye size={15} />}
                  </button>
                }
              />

              {/* Strength Meter */}
              <div className="rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-3">
                <div className="mb-2 flex items-center justify-between text-xs">
                  <span className="text-[var(--cn-text-secondary)]">密码强度</span>
                  <span className="font-semibold" style={{ color: strength.color }}>
                    {strength.label}
                  </span>
                </div>
                <div className="grid grid-cols-4 gap-1.5">
                  {[1, 2, 3, 4].map((lvl) => (
                    <div
                      key={lvl}
                      className="h-1.5 rounded-full transition-colors"
                      style={{
                        background:
                          strength.score >= lvl ? strength.color : "var(--cn-border-strong)",
                      }}
                    />
                  ))}
                </div>
                <div className="mt-2.5 grid grid-cols-2 gap-1.5 text-[11.5px] text-[var(--cn-text-secondary)]">
                  <span className="flex items-center gap-1">
                    <Check
                      size={12}
                      style={{
                        color: strength.checks.minLength
                          ? "var(--cn-success)"
                          : "var(--cn-text-muted)",
                      }}
                    />
                    长度 ≥ 10 位
                  </span>
                  <span className="flex items-center gap-1">
                    <Check
                      size={12}
                      style={{
                        color: strength.checks.hasMixedCase
                          ? "var(--cn-success)"
                          : "var(--cn-text-muted)",
                      }}
                    />
                    包含大小写字母
                  </span>
                  <span className="flex items-center gap-1">
                    <Check
                      size={12}
                      style={{
                        color: strength.checks.hasNumber
                          ? "var(--cn-success)"
                          : "var(--cn-text-muted)",
                      }}
                    />
                    包含数字
                  </span>
                  <span className="flex items-center gap-1">
                    <Check
                      size={12}
                      style={{
                        color: strength.checks.hasSymbol
                          ? "var(--cn-success)"
                          : "var(--cn-text-muted)",
                      }}
                    />
                    包含特殊符号
                  </span>
                </div>
              </div>

              <Input
                label="确认主密码"
                type={showPassword ? "text" : "password"}
                value={confirmPassword}
                onChange={(e) => setConfirmPassword(e.target.value)}
                placeholder="再次输入主密码"
                autoComplete="new-password"
                leftIcon={<Lock size={15} />}
              />

              {step1Error && (
                <div className="rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2 text-xs text-[var(--cn-danger)]">
                  {step1Error}
                </div>
              )}

              <div className="flex items-center justify-end pt-2">
                <Button
                  type="submit"
                  variant="primary"
                  size="lg"
                  loading={step1Loading}
                  disabled={!masterPassword || !confirmPassword}
                  rightIcon={<ArrowRight size={16} />}
                >
                  生成密钥与 24 词恢复套件
                </Button>
              </div>
            </form>
          )}

          {/* STEP 2: 24-word BIP-39 Recovery Kit */}
          {step === 2 && (
            <div className="space-y-4">
              <div className="rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] p-3 text-xs leading-relaxed text-[var(--cn-text-primary)]">
                <strong>极其重要：</strong>{isTauri && "CloudNotes 采用零知识加密架构，任何服务器都不保存您的密码。"}若忘记主密码，以下{" "}
                <strong>24 个 BIP-39 恢复词</strong> 是找回所有笔记的唯一方式。
                {!isTauri && "请尽快离线备份，自动锁定或刷新后将无法重新查看。"}
              </div>

              <div className="grid grid-cols-3 gap-2 sm:grid-cols-4">
                {recoveryWords.map((word, idx) => (
                  <div
                    key={idx}
                    className="flex items-center gap-1.5 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-2.5 py-2 font-mono text-xs"
                  >
                    <span className="w-5 text-[11px] text-[var(--cn-text-muted)]">
                      {idx + 1}.
                    </span>
                    <span className="font-semibold text-[var(--cn-text-primary)]">{word}</span>
                  </div>
                ))}
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="secondary"
                  size="sm"
                  leftIcon={copiedWords ? <Check size={14} /> : <Copy size={14} />}
                  onClick={() => void handleCopyRecoveryWords()}
                >
                  {copiedWords ? "已复制全部 24 词" : "复制恢复套件"}
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  leftIcon={<Printer size={14} />}
                  onClick={handlePrintRecoveryCard}
                >
                  打印离线恢复卡片
                </Button>
              </div>

              <label className="flex cursor-pointer items-center gap-2 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-3 text-xs text-[var(--cn-text-primary)]">
                <input
                  type="checkbox"
                  checked={backedUpConfirmed}
                  onChange={(e) => setBackedUpConfirmed(e.target.checked)}
                  className="h-4 w-4 accent-[var(--cn-accent)]"
                />
                <span>我已将上述 24 个恢复词抄写或打印并妥善保存在安全位置</span>
              </label>

              <div className="flex items-center justify-end pt-1">
                <Button
                  variant="primary"
                  size="lg"
                  disabled={!backedUpConfirmed}
                  rightIcon={<ArrowRight size={16} />}
                  onClick={() => setStep(3)}
                >
                  下一步：随机核验 3 个词
                </Button>
              </div>
            </div>
          )}

          {/* STEP 3: Random 3-word Verification Challenge */}
          {step === 3 && (
            <form onSubmit={handleVerifyStep3} className="space-y-4">
              <p className="m-0 text-sm text-[var(--cn-text-secondary)]">
                为确保您的恢复套件备份准确无误，请根据刚才保存的列表填写以下 3 个指定位置的助记词：
              </p>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                {challengeIndices.map((idx) => (
                  <Input
                    key={idx}
                    label={`第 #${idx + 1} 个词`}
                    value={challengeAnswers[idx] ?? ""}
                    onChange={(e) =>
                      setChallengeAnswers((prev) => ({
                        ...prev,
                        [idx]: e.target.value,
                      }))
                    }
                    placeholder={`输入 #${idx + 1} 单词`}
                    autoComplete="off"
                    spellCheck={false}
                  />
                ))}
              </div>

              {step3Error && (
                <div className="rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2 text-xs text-[var(--cn-danger)]">
                  {step3Error}
                </div>
              )}

              <div className="flex items-center justify-between pt-2">
                <Button
                  variant="ghost"
                  leftIcon={<ArrowLeft size={15} />}
                  onClick={() => setStep(2)}
                >
                  返回查看 24 词
                </Button>
                <Button
                  type="submit"
                  variant="primary"
                  size="lg"
                  rightIcon={<ArrowRight size={16} />}
                >
                  {isTauri ? "验证通过，配置便捷解锁" : "验证并进入工作空间"}
                </Button>
              </div>
            </form>
          )}

          {/* STEP 4: Optional PIN + Biometric/Keychain */}
          {step === 4 && (
            <form onSubmit={(e) => void handleFinishStep4(e)} className="space-y-4">
              <div className="rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
                <label className="flex cursor-pointer items-center justify-between">
                  <div>
                    <div className="text-sm font-medium text-[var(--cn-text-primary)]">
                      启用本地快捷 PIN 解锁
                    </div>
                    <div className="text-xs text-[var(--cn-text-secondary)]">
                      自动锁屏或手动锁定后可用 PIN 秒开，连续输错 10 次将自动禁用并要求主密码
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    checked={enablePin}
                    onChange={(e) => setEnablePin(e.target.checked)}
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                  />
                </label>

                {enablePin && (
                  <div className="mt-4 space-y-3 border-t border-[var(--cn-border)] pt-3">
                    <div className="flex flex-wrap gap-2">
                      {(
                        [
                          { id: "digits4", label: "4 位数字" },
                          { id: "digits6", label: "6 位数字（推荐）" },
                          { id: "alphanumeric", label: "字母数字混合" },
                        ] as { id: PinFormat; label: string }[]
                      ).map((opt) => (
                        <button
                          key={opt.id}
                          type="button"
                          onClick={() => {
                            setPinFormat(opt.id);
                            setPinCode("");
                            setPinConfirm("");
                          }}
                          className={`rounded-md border px-3 py-1.5 text-xs font-medium transition-colors ${
                            pinFormat === opt.id
                              ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                              : "border-[var(--cn-border)] bg-[var(--cn-bg-surface)] text-[var(--cn-text-secondary)]"
                          }`}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>

                    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                      <Input
                        label="输入 PIN"
                        type="password"
                        inputMode={pinFormat === "alphanumeric" ? "text" : "numeric"}
                        maxLength={pinFormat === "digits4" ? 4 : pinFormat === "digits6" ? 6 : 32}
                        value={pinCode}
                        onChange={(e) => setPinCode(e.target.value)}
                        placeholder={
                          pinFormat === "digits4"
                            ? "4 位数字"
                            : pinFormat === "digits6"
                              ? "6 位数字"
                              : "至少 4 位字符"
                        }
                      />
                      <Input
                        label="确认 PIN"
                        type="password"
                        inputMode={pinFormat === "alphanumeric" ? "text" : "numeric"}
                        maxLength={pinFormat === "digits4" ? 4 : pinFormat === "digits6" ? 6 : 32}
                        value={pinConfirm}
                        onChange={(e) => setPinConfirm(e.target.value)}
                        placeholder="再次输入 PIN"
                      />
                    </div>
                  </div>
                )}
              </div>

              <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
                <label className="flex cursor-pointer items-center justify-between gap-3">
                  <div className="flex items-center gap-2.5">
                    <KeyRound size={16} className="text-[var(--cn-accent)]" />
                    <div>
                      <div className="text-sm font-medium text-[var(--cn-text-primary)]">
                        系统钥匙串安全托管（Keychain / DPAPI）
                      </div>
                      <div className="text-xs text-[var(--cn-text-secondary)]">
                        允许深度锁定后通过系统硬件安全模块配合 PIN/生物识别解封密钥
                      </div>
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    checked={enableKeychain}
                    onChange={(e) => setEnableKeychain(e.target.checked)}
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                  />
                </label>

                <label
                  className={`flex items-center justify-between gap-3 pt-2 border-t border-[var(--cn-border)] ${
                    status?.biometric_available ? "cursor-pointer" : "opacity-60 cursor-not-allowed"
                  }`}
                >
                  <div className="flex items-center gap-2.5">
                    <Fingerprint size={16} className="text-[var(--cn-accent)]" />
                    <div>
                      <div className="text-sm font-medium text-[var(--cn-text-primary)]">
                        生物识别解锁（Windows Hello / Touch ID / 指纹）
                      </div>
                      <div className="text-xs text-[var(--cn-text-secondary)]">
                        {status?.biometric_available
                          ? "当前设备支持系统生物识别，启用后可一键解锁"
                          : "当前设备未检测到可用的系统生物识别模块"}
                      </div>
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    disabled={!status?.biometric_available}
                    checked={enableBiometric}
                    onChange={(e) => setEnableBiometric(e.target.checked)}
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                  />
                </label>
              </div>

              {step4Error && (
                <div className="rounded-lg border border-[var(--cn-danger)] bg-[var(--cn-danger-soft)] px-3 py-2 text-xs text-[var(--cn-danger)]">
                  {step4Error}
                </div>
              )}

              <div className="flex items-center justify-between pt-2">
                <Button
                  variant="ghost"
                  onClick={() => completeOnboarding()}
                >
                  跳过此步，直接进入
                </Button>
                <Button
                  type="submit"
                  variant="primary"
                  size="lg"
                  loading={step4Loading}
                  leftIcon={<CheckCircle2 size={16} />}
                >
                  完成配置并进入工作空间
                </Button>
              </div>
            </form>
          )}
        </div>
      </div>
    </div>
  );
}
