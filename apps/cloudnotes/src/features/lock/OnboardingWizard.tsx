import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { Badge, Button, Input, useToast } from "@cloudnotes/ui";
import { AlertTriangle, ArrowLeft, ArrowRight, Check, Copy, Printer } from "lucide-react";
import React, { useEffect, useRef, useState } from "react";
import { NewPinFields, readNewPin } from "./PinFields";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { LogoutButton } from "./WebSession";
import { formatAppError } from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";

type WizardStep = 1 | 2 | 3;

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
  const isTauri = useSecurityStore((s) => s.isTauri);
  const initPin = useSecurityStore((s) => s.initPin);
  const completeOnboarding = useSecurityStore((s) => s.completeOnboarding);

  const [step, setStep] = useState<WizardStep>(1);
  const screen = useRef<HTMLDivElement>(null);
  useEffect(() => { screen.current?.scrollTo(0, 0); }, [step]);

  // Step 1 state
  const [workspaceName, setWorkspaceName] = useState("个人知识库");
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

  const handleStep1Submit = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (step1Loading) return;
    setStep1Loading(true);
    setStep1Error(null);
    try {
      const pin = readNewPin(new FormData(event.currentTarget));
      const res = await initPin({
        pin,
        initial_workspace_name: workspaceName.trim() || "个人知识库",
      });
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
    const formatted = recoveryWords.join(" ");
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

    setRecoveryWords([]);
    setChallengeAnswers({});
    completeOnboarding();
    pushToast({ title: "PIN 和恢复套件已设置", variant: "success" });
  };

  const stepLabels = [
    { id: 1, title: "设置 PIN" },
    { id: 2, title: "备份恢复词" },
    { id: 3, title: "核对备份" },
  ];

  return (
    <div ref={screen} className="cn-auth-screen h-full w-full overflow-y-auto bg-[var(--cn-bg-app)]">
      {/* Dedicated printable 24-word BIP-39 Recovery Card */}
      {step === 2 && recoveryWords.length > 0 && (
        <div className="cn-print-only p-8">
          <div className="cn-recovery-print-card">
            <div className="mb-4 flex items-center justify-between border-b border-gray-300 pb-3">
              <div>
                <h1 className="text-xl font-bold text-gray-900">
                  CloudNotes 保险库恢复套件 (BIP-39)
                </h1>
                <p className="mt-1 text-xs text-gray-600">
                  请妥善保存在防火/防潮的物理安全位置，切勿拍照上传至公网或分享给任何人。
                </p>
              </div>
              <div className="text-right text-xs text-gray-500">
                <div>工作空间 {workspaceName || "个人知识库"}</div>
                <div>生成日期 {new Date().toLocaleDateString()}</div>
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
              忘记 PIN 时，按顺序输入全部 24 个恢复词即可重设 PIN。请另行备份笔记数据。
            </div>
          </div>
        </div>
      )}

      {/* Interactive Screen UI */}
      <div className="cn-screen-only flex min-h-full items-center justify-center p-4 sm:p-8">
        <div className="cn-auth-card w-full min-w-0 max-w-2xl rounded-2xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-4 shadow-lg sm:p-8">
          {/* Header */}
          <div className="mb-6 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <CloudNotesLogo size={52} />
              <div>
                <h1 className="m-0 text-lg font-semibold text-[var(--cn-text-primary)]">
                  初始化 CloudNotes 加密保险库
                </h1>
                <p className="mt-0.5 text-xs text-[var(--cn-text-secondary)]">
                  {isTauri ? "本机加密存储" : "服务器加密存储"}
                </p>
              </div>
            </div>
            <Badge variant="accent" size="md">
              步骤 {step} / {stepLabels.length}
            </Badge>
          </div>

          {!isTauri && step === 1 && (
            <div className="mb-5 flex items-start gap-2.5 rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] p-3 text-xs text-[var(--cn-text-primary)]">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-[var(--cn-warning)]" />
              <div>
                正常登录后直接进入笔记，手动锁定或超时后用 PIN 解锁。服务器会保存加密的解锁凭据，可读取笔记和附件。
              </div>
            </div>
          )}

          {step === 1 && <SwitchConnection />}
          {!isTauri && step === 1 && <div className="mb-4"><LogoutButton /></div>}

          {/* Progress Stepper */}
          <div className="mb-6 grid grid-cols-3 gap-2">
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

          {step === 1 && (
            <form onSubmit={handleStep1Submit}>
              <fieldset disabled={step1Loading} className="min-w-0 space-y-4">
                <Input label="首个工作空间名称" value={workspaceName} autoComplete="off"
                  onChange={(event) => setWorkspaceName(event.target.value)} />
                <p className="text-xs text-[var(--cn-text-secondary)]">
                  设置 6 位数字 PIN 后，系统将生成一套仅在本次初始化时展示的恢复词。请准备好离线备份。
                </p>
                <div className="grid gap-3 sm:grid-cols-2">
                  <NewPinFields initial />
                </div>
                {step1Error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{step1Error}</p>}
                <div className="flex justify-end">
                  <Button type="submit" variant="primary" size="lg" loading={step1Loading}
                    rightIcon={<ArrowRight size={16} />}>生成 24 词恢复套件</Button>
                </div>
              </fieldset>
            </form>
          )}

          {/* STEP 2: 24-word BIP-39 Recovery Kit */}
          {step === 2 && (
            <div className="space-y-4">
              <div className="rounded-lg border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] p-3 text-xs leading-relaxed text-[var(--cn-text-primary)]">
                <strong>请按顺序离线保存全部 24 个恢复词。</strong>
                退出、刷新或锁定后，系统将不再展示。忘记 PIN 时，需要全部 24 个词来重设。
                {!isTauri && "无法登录时，可用用户名和指定的 3 个恢复词登录，登录后仍需 PIN。"}
              </div>

              <div className="grid grid-cols-2 gap-2 min-[420px]:grid-cols-3 sm:grid-cols-4">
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
                  核对 3 个恢复词
                </Button>
              </div>
            </div>
          )}

          {/* STEP 3: Random 3-word Verification Challenge */}
          {step === 3 && (
            <form onSubmit={handleVerifyStep3} className="space-y-4">
              <p className="m-0 text-sm text-[var(--cn-text-secondary)]">
                请根据备份，按下列序号输入 3 个恢复词。
              </p>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                {challengeIndices.map((idx) => (
                  <Input
                    key={idx}
                    label={`第 ${idx + 1} 个词`} type="password" autoCapitalize="none" required
                    value={challengeAnswers[idx] ?? ""}
                    onChange={(e) =>
                      setChallengeAnswers((prev) => ({
                        ...prev,
                        [idx]: e.target.value,
                      }))
                    }
                    placeholder="输入单词"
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

              <div className="flex flex-wrap items-center justify-between gap-2 pt-2">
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
                  验证并进入
                </Button>
              </div>
            </form>
          )}

        </div>
      </div>
    </div>
  );
}
