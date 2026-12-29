import { Button, Modal } from "@cloudnotes/ui";
import { HardDrive } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { remoteAddress } from "@/lib/connection";
import { formatAppError, parseAppError } from "@/lib/ipc";
import { offlineProfiles, type OfflineProfile } from "@/lib/offline";
import type { WebSessionUser } from "@/lib/web";
import { resumeOffline } from "@/stores/securityStore";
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
  useEffect(() => {
    if (profile) return;
    let active = true;
    void offlineProfiles().then(list => {
      if (active) setProfiles(list.filter(p => !remoteAddress() || p.address === remoteAddress()));
    }).catch(err => { if (active) setError(formatAppError(err)); });
    return () => { active = false; };
  }, [profile]);
  const available = profile ? [profile] : profiles.filter(p => p.pin);
  if (!available.length) {
    if (error) return <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>;
    return profiles.length ? <p className="text-xs text-[var(--cn-text-muted)]">
      在线登录后，在侧栏的离线同步中设置本机 PIN，断网时即可打开缓存。
    </p> : null;
  }

  async function unlock(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const id = String(data.get("profile") ?? available[0].id);
    const input = form.elements.namedItem("pin");
    if (input instanceof HTMLInputElement) input.value = "";
    setBusy(true);
    setError("");
    try {
      const user = await resumeOffline(id, String(data.get("pin")));
      onOpen?.(user);
    } catch (err) {
      const failure = parseAppError(err);
      if (failure?.code === "PinDisabledRequireMaster") setError("本机 PIN 已停用。请联网登录原账号后重新设置。");
      else if (failure?.code === "InvalidCredentials") setError(`本机 PIN 错误，还可尝试 ${failure.detail.remaining_attempts} 次。`);
      else setError(formatAppError(err));
      setBusy(false);
    }
  }

  return <>
    <Button type="button" className="w-full" disabled={disabled} leftIcon={<HardDrive size={15} />}
      onClick={() => { setError(""); setOpen(true); }}>用本机 PIN 离线打开</Button>
    <Modal open={open} size="sm" title="打开加密缓存" onClose={() => { if (!busy) setOpen(false); }}>
      <form onSubmit={unlock} className="space-y-4">
        {available.length > 1 ? (
          <select className="h-10 w-full rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] text-sm"
            name="profile" aria-label="选择离线缓存" disabled={busy} required>
            {available.map(p => <option key={p.id} value={p.id}>{p.address} · {p.id.slice(0, 8)}</option>)}
          </select>
        ) : <bdi className="break-all text-sm">{available[0].address}</bdi>}
        <PinField label="本机离线 PIN" name="pin" autoFocus />
        <p className="text-xs leading-relaxed text-[var(--cn-text-muted)]">
          此 PIN 仅在本机验证。恢复联网后自动同步，若服务器会话失效，请重新登录原账号。
        </p>
        {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
        <Button type="submit" variant="primary" className="w-full" loading={busy}>解锁本机缓存</Button>
      </form>
    </Modal>
  </>;
}
