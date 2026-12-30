import { Button, Modal } from "@cloudnotes/ui";
import { Fingerprint, HardDrive } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import {
  biometricLabel,
  getBiometricCapability,
  getBiometricPrefs,
  isBiometricCanceled,
  type BiometricCapability,
} from "@/lib/biometric";
import { nativeShell, remoteAddress } from "@/lib/connection";
import { formatAppError, parseAppError } from "@/lib/ipc";
import { offlineProfiles, type OfflineProfile } from "@/lib/offline";
import type { WebSessionUser } from "@/lib/web";
import { resumeOffline, resumeOfflineBiometric } from "@/stores/securityStore";
import { PinField } from "@/features/lock/PinFields";

interface Props {
  disabled?: boolean;
  profile?: OfflineProfile;
  onOpen?: (user: WebSessionUser) => void;
}

export function OfflineAccess({ disabled, profile, onOpen }: Props) {
  const [profiles, setProfiles] = useState<OfflineProfile[]>([]);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [selectedId, setSelectedId] = useState("");
  const [bioCap, setBioCap] = useState<BiometricCapability | null>(null);
  const modalAutoPrompted = useRef(false);

  useEffect(() => {
    if (!nativeShell()) return;
    let active = true;
    void getBiometricCapability().then((cap) => { if (active) setBioCap(cap); });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    if (profile) return;
    let active = true;
    void offlineProfiles().then(list => {
      if (active) setProfiles(list.filter(p => !remoteAddress() || p.address === remoteAddress()));
    }).catch(err => { if (active) setError(formatAppError(err)); });
    return () => { active = false; };
  }, [profile]);

  const available = profile
    ? [profile]
    : profiles.filter(p => p.pin || (p.biometric && bioCap?.available));
  const selected = available.find(p => p.id === selectedId) ?? available[0];
  const canBiometric = Boolean(selected?.biometric && bioCap?.available);

  const unlockByBiometric = useCallback(async (target?: OfflineProfile) => {
    const item = target ?? selected;
    if (!item || busy) return;
    setBusy(true);
    setError("");
    try {
      const user = await resumeOfflineBiometric(item.id);
      setOpen(false);
      onOpen?.(user);
    } catch (err) {
      if (!isBiometricCanceled(err)) {
        setError(formatAppError(err));
      }
      setBusy(false);
    }
  }, [selected, busy, onOpen]);

  useEffect(() => {
    if (!open) {
      modalAutoPrompted.current = false;
      return;
    }
    if (!canBiometric || !selected || modalAutoPrompted.current) return;
    if (!getBiometricPrefs(selected.address).autoPrompt) return;
    modalAutoPrompted.current = true;
    void unlockByBiometric(selected);
  }, [open, canBiometric, selected, unlockByBiometric]);

  if (!available.length) {
    if (error) return <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>;
    return profiles.length ? <p className="text-xs text-[var(--cn-text-muted)]">
      在线登录后，在侧栏的离线同步中设置本机 PIN 或开启生物认证，断网时即可打开缓存。
    </p> : null;
  }

  async function unlock(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || !selected) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const id = String(data.get("profile") ?? selected.id);
    const input = form.elements.namedItem("pin");
    if (input instanceof HTMLInputElement) input.value = "";
    setBusy(true);
    setError("");
    try {
      const user = await resumeOffline(id, String(data.get("pin")));
      setOpen(false);
      onOpen?.(user);
    } catch (err) {
      const failure = parseAppError(err);
      if (failure?.code === "PinDisabledRequireMaster") setError("本机 PIN 已停用。请联网登录原账号后重新设置。");
      else if (failure?.code === "InvalidCredentials") setError(`本机 PIN 错误，还可尝试 ${failure.detail.remaining_attempts} 次。`);
      else setError(formatAppError(err));
      setBusy(false);
    }
  }

  const anyBio = available.some(p => p.biometric && bioCap?.available);

  return <>
    <Button type="button" className="w-full" disabled={disabled} leftIcon={<HardDrive size={15} />}
      onClick={() => { setError(""); setSelectedId(available[0].id); setOpen(true); }}>
      {anyBio ? `用${biometricLabel(bioCap)} / PIN 离线打开` : "用本机 PIN 离线打开"}
    </Button>
    <Modal open={open} size="sm" title="打开加密缓存" onClose={() => { if (!busy) setOpen(false); }}>
      <form onSubmit={unlock} className="space-y-4">
        {available.length > 1 ? (
          <select className="h-10 w-full rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] text-sm"
            name="profile" aria-label="选择离线缓存" disabled={busy} required
            value={selected?.id ?? ""} onChange={(e) => setSelectedId(e.target.value)}>
            {available.map(p => <option key={p.id} value={p.id}>{p.address} · {p.id.slice(0, 8)}</option>)}
          </select>
        ) : <bdi className="break-all text-sm">{selected?.address}</bdi>}
        {canBiometric && (
          <Button type="button" variant="primary" className="w-full" loading={busy}
            leftIcon={<Fingerprint size={16} />} onClick={() => void unlockByBiometric()}>
            使用{biometricLabel(bioCap)}解锁本机缓存
          </Button>
        )}
        {selected?.pin && <PinField label="本机离线 PIN" name="pin" autoFocus={!canBiometric} />}
        <p className="text-xs leading-relaxed text-[var(--cn-text-muted)]">
          仅在本机验证。恢复联网后自动同步，若服务器会话失效，请重新登录原账号。
        </p>
        {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
        {selected?.pin && (
          <Button type="submit" variant={canBiometric ? "secondary" : "primary"} className="w-full" loading={busy}>
            使用 PIN 解锁本机缓存
          </Button>
        )}
      </form>
    </Modal>
  </>;
}
