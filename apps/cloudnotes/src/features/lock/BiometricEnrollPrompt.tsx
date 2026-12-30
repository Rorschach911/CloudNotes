import { Button, Modal, useToast } from "@cloudnotes/ui";
import { Fingerprint, ShieldCheck } from "lucide-react";
import { useEffect, useState } from "react";
import {
  biometricLabel,
  enrollRemoteBiometric,
  getBiometricCapability,
  getBiometricPrefs,
  getRemoteBiometric,
  isBiometricCanceled,
  saveBiometricPrefs,
  type BiometricCapability,
} from "@/lib/biometric";
import { nativeShell, remoteAddress } from "@/lib/connection";
import { formatAppError } from "@/lib/ipc";
import { useOffline } from "@/lib/offline";
import type { WebSessionUser } from "@/lib/web";
import { useSecurityStore } from "@/stores/securityStore";

/**
 * 新设备首次登录并解锁后的生物认证开启引导。
 * 仅在支持硬件生物认证的原生端（macOS / iOS / Android）且本机尚未为当前账号绑定时展示一次。
 */
export function BiometricEnrollPrompt({ user }: { user: WebSessionUser }) {
  const { pushToast } = useToast();
  const lockState = useSecurityStore((s) => s.status?.lock_state);
  const localUnlock = useOffline((s) => s.localUnlock);
  const [open, setOpen] = useState(false);
  const [cap, setCap] = useState<BiometricCapability | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const address = remoteAddress();

  useEffect(() => {
    if (!nativeShell() || !address || user.must_change || lockState !== "unlocked" || localUnlock) {
      return;
    }
    let active = true;
    const prefs = getBiometricPrefs(address);
    if (prefs.dismissedEnrollUserId === user.id) return;

    void Promise.all([getBiometricCapability(), getRemoteBiometric(address)]).then(([capability, bound]) => {
      if (!active || !capability.available) return;
      if (bound && bound.user_id === user.id) return;
      setCap(capability);
      setOpen(true);
    });
    return () => { active = false; };
  }, [address, user.id, user.must_change, lockState, localUnlock]);

  if (!open || !cap) return null;

  const label = biometricLabel(cap);

  async function enableNow() {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await enrollRemoteBiometric(user);
      setOpen(false);
      pushToast({
        title: `已开启${label}`,
        description: `下次在本机登录或解锁 PIN 码时，可直接通过${label}完成验证。`,
        variant: "success",
      });
    } catch (err) {
      if (!isBiometricCanceled(err)) {
        setError(formatAppError(err));
      }
      setBusy(false);
    }
  }

  function dismiss() {
    if (busy) return;
    saveBiometricPrefs({ dismissedEnrollUserId: user.id }, address);
    setOpen(false);
  }

  return (
    <Modal open={open} size="sm" title={`开启${label}`} onClose={dismiss}>
      <div className="space-y-4">
        <div className="flex items-start gap-3 rounded-xl bg-[var(--cn-bg-elevated)] p-3.5">
          <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]">
            <Fingerprint size={22} aria-hidden />
          </div>
          <div className="space-y-1 text-xs leading-relaxed text-[var(--cn-text-secondary)]">
            <p className="m-0 text-sm font-medium text-[var(--cn-text-primary)]">
              为 <bdi>{user.username}</bdi> 开启本机生物认证？
            </p>
            <p className="m-0">
              开启后，在此设备上再次登录将自动唤起{label}（无需再输密码或动态码），也可一键解锁 PIN 码与离线缓存。
            </p>
          </div>
        </div>
        <div className="flex items-center gap-2 text-xs text-[var(--cn-text-muted)]">
          <ShieldCheck size={14} className="shrink-0 text-[var(--cn-success)]" aria-hidden />
          <span>设备密钥仅托管于本机安全硬件，系统增删指纹或修改密码后自动失效，也可随时在设置中远程吊销。</span>
        </div>
        {error && <p role="alert" className="m-0 text-xs text-[var(--cn-danger)]">{error}</p>}
        <div className="flex flex-col gap-2 sm:flex-row-reverse">
          <Button variant="primary" className="w-full sm:w-auto" loading={busy}
            leftIcon={<Fingerprint size={15} />} onClick={() => void enableNow()}>
            立即开启{label}
          </Button>
          <Button variant="ghost" className="w-full sm:w-auto" disabled={busy} onClick={dismiss}>
            暂不开启
          </Button>
        </div>
      </div>
    </Modal>
  );
}
