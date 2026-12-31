import type { SecurityPolicy } from "@cloudnotes/shared-types";
import { Button } from "@cloudnotes/ui";
import { Fingerprint } from "lucide-react";
import { useEffect, useState } from "react";
import { hint, section, useAction } from "@/features/account/shared";
import { NewPinFields, PinField, readNewPin } from "@/features/lock/PinFields";
import { LogoutButton } from "@/features/lock/WebSession";
import {
  biometricLabel,
  getBiometricCapability,
  getBiometricPrefs,
  getRemoteBiometric,
  isBiometricCanceled,
  saveBiometricPrefs,
  setLocalBiometric,
  type BiometricCapability,
  type RemoteBiometricInfo,
} from "@/lib/biometric";
import { nativeShell, remoteAddress } from "@/lib/connection";
import { currentReplica, setOfflineBiometric } from "@/lib/offline";
import { useSecurityStore } from "@/stores/securityStore";

const deviceSettings = [
  { key: "lock_on_minimize", label: "窗口最小化时锁定" },
  { key: "lock_on_system_sleep", label: "系统休眠或锁屏时自动锁定" },
  { key: "immediate_deep_lock", label: "手动锁屏直接进入深度锁定" },
  { key: "clear_clipboard_on_lock", label: "锁屏时自动清空剪贴板" },
  { key: "exclude_from_capture", label: "防截屏和防录屏" },
  { key: "blind_quick_capture_when_locked", label: "锁屏时允许公钥盲投速记" },
] as const;
const select = "h-9 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2 text-xs";

function ChangePin() {
  const changePin = useSecurityStore((s) => s.changePin);
  const local = useSecurityStore((s) => s.isTauri);
  const { run, busy, notice } = useAction();
  return (
    <form className={section} onSubmit={(event) => {
      event.preventDefault();
      const form = event.currentTarget;
      const data = new FormData(form);
      void run(async () => {
        await changePin(String(data.get("current_pin")), readNewPin(data));
        form.reset();
      }, "PIN 已更新。");
    }}>
      <h4 className="m-0 text-sm font-semibold">修改 PIN</h4>
      <p className={hint}>快速锁定和深度锁定均需输入 6 位数字 PIN。忘记 PIN 时，可在锁屏页用全部 24 个恢复词重设。</p>
      {!local && <p className={hint}>修改 PIN 后，其他设备将退出登录，已授权的 MCP 密钥将失效。</p>}
      <fieldset className="grid min-w-0 gap-3 sm:grid-cols-3" disabled={busy}>
        <PinField label="当前 PIN" name="current_pin" />
        <NewPinFields />
      </fieldset>
      {notice}
      <Button type="submit" variant="primary" size="sm" loading={busy}>保存新 PIN</Button>
    </form>
  );
}

function BiometricPinCard({ local, enabled }: { local: boolean; enabled: boolean }) {
  const address = remoteAddress();
  const scope = local ? null : address;
  const [cap, setCap] = useState<BiometricCapability | null>(null);
  const [remoteBio, setRemoteBio] = useState<RemoteBiometricInfo | null>(null);
  const [prefs, setPrefs] = useState(() => getBiometricPrefs(scope));
  const { run, busy, notice, clearNotice } = useAction();

  useEffect(() => {
    if (!nativeShell()) return;
    let active = true;
    void Promise.all([
      getBiometricCapability(),
      !local && address ? getRemoteBiometric(address) : Promise.resolve(null),
    ]).then(([c, r]) => {
      if (!active) return;
      setCap(c);
      setRemoteBio(r);
    });
    return () => { active = false; };
  }, [local, address]);

  if (!nativeShell() || !cap?.available) return null;
  const label = biometricLabel(cap);

  function toggleLocal(nextEnabled: boolean) {
    clearNotice();
    void run(async () => {
      try {
        const status = await setLocalBiometric(nextEnabled);
        useSecurityStore.setState({ status });
      } catch (err) {
        if (isBiometricCanceled(err)) return;
        throw err;
      }
    }, nextEnabled ? `已开启${label}解锁 PIN 码。` : `已关闭${label}解锁 PIN 码。`);
  }

  function toggleRemotePin(checked: boolean) {
    clearNotice();
    const next = saveBiometricPrefs({ pinUnlock: checked }, scope);
    setPrefs(next);
    if (currentReplica()) {
      void run(async () => {
        try {
          await setOfflineBiometric(checked);
        } catch (err) {
          if (isBiometricCanceled(err)) {
            setPrefs(saveBiometricPrefs({ pinUnlock: !checked }, scope));
            return;
          }
          throw err;
        }
      }, checked ? `已开启${label}解锁 PIN 码与离线缓存。` : `已关闭${label}解锁 PIN 码。`);
    }
  }

  return (
    <section className={section}>
      <h4 className="m-0 flex items-center gap-1.5 text-sm font-semibold">
        <Fingerprint size={15} className="text-[var(--cn-accent)]" aria-hidden />
        生物认证解锁 PIN 码（{label}）
      </h4>
      {local ? (
        <div className="space-y-2.5 text-xs">
          <p className={hint}>开启后，本地保险库锁屏时可直接通过{label}解锁，无需每次输入 6 位 PIN 码。系统增删指纹或面容后自动失效。</p>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2">
            <span>当前状态：{enabled ? "已开启" : "未开启"}</span>
            <Button variant={enabled ? "danger" : "primary"} size="sm" loading={busy}
              onClick={() => toggleLocal(!enabled)}>
              {enabled ? `关闭${label}解锁` : `开启${label}解锁`}
            </Button>
          </div>
          {enabled && (
            <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2">
              <span>主动打开或回到锁屏窗口时自动弹出{label}验证框</span>
              <input type="checkbox" className="h-4 w-4 accent-[var(--cn-accent)]"
                checked={prefs.autoPrompt}
                onChange={(e) => setPrefs(saveBiometricPrefs({ autoPrompt: e.target.checked }, scope))} />
            </label>
          )}
        </div>
      ) : remoteBio ? (
        <div className="space-y-2 text-xs">
          <p className={hint}>已绑定账号 <bdi>{remoteBio.username}</bdi> 的{label}，可用于解锁服务器 PIN 锁及离线加密缓存。如需解绑请前往「账号管理 → 登录方式」。</p>
          <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2">
            <span>允许使用{label}解锁 PIN 码（含离线缓存）</span>
            <input type="checkbox" className="h-4 w-4 accent-[var(--cn-accent)]" disabled={busy}
              checked={prefs.pinUnlock}
              onChange={(e) => toggleRemotePin(e.target.checked)} />
          </label>
          <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2">
            <span>主动打开登录或回到锁屏窗口时自动弹出{label}验证框</span>
            <input type="checkbox" className="h-4 w-4 accent-[var(--cn-accent)]" disabled={busy}
              checked={prefs.autoPrompt}
              onChange={(e) => setPrefs(saveBiometricPrefs({ autoPrompt: e.target.checked }, scope))} />
          </label>
        </div>
      ) : (
        <p className={hint}>当前设备尚未开启生物认证。请前往「账号管理 → 登录方式 → 生物认证」为本机绑定{label}。</p>
      )}
      {notice}
    </section>
  );
}

export function PinSettings({ policy }: { policy: SecurityPolicy }) {
  const local = useSecurityStore((s) => s.isTauri);
  const updatePolicy = useSecurityStore((s) => s.updatePolicy);
  const [draft, setDraft] = useState(policy);
  const { run, busy, notice } = useAction();
  useEffect(() => setDraft(policy), [policy]);
  function save() {
    void run(async () => {
      const status = await updatePolicy({
        policy: {
          ...draft,
          pin_enabled: true,
          pin_format: "digits6",
          lock_on_startup: true,
          keychain_enabled: true,
          biometric_enabled: local ? draft.biometric_enabled : false,
          blind_quick_capture_when_locked: local && draft.blind_quick_capture_when_locked,
          immediate_deep_lock: local && draft.immediate_deep_lock,
        },
      });
      setDraft(status.policy);
    }, "安全策略已更新。");
  }

  return (
    <>
      <BiometricPinCard local={local} enabled={policy.biometric_enabled} />
      <section className={section}>
        <div className="flex items-center justify-between">
          <h4 className="m-0 text-sm font-semibold">自动锁定</h4>
          {!local && <LogoutButton />}
        </div>
        <fieldset disabled={busy} className="min-w-0 space-y-3">
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="grid gap-1 text-xs">
              无操作自动锁定
              <select className={select} value={draft.auto_lock_idle_secs}
                onChange={(e) => setDraft({ ...draft, auto_lock_idle_secs: Number(e.target.value) })}>
                {[1, 3, 5, 15, 30].map((m) => <option key={m} value={m * 60}>{m} 分钟</option>)}
                {local && <option value={0}>永不自动锁定</option>}
              </select>
            </label>
            <label className="grid gap-1 text-xs">
              快速锁定后转为深度锁定
              <select className={select} value={draft.deep_lock_grace_secs}
                onChange={(e) => setDraft({ ...draft, deep_lock_grace_secs: Number(e.target.value) })}>
                {local && <option value={0}>立即深度锁定</option>}
                {(local ? [5, 15, 60] : [1, 3, 5, 15, 30]).map((m) => (
                  <option key={m} value={m * 60}>{m} 分钟</option>
                ))}
              </select>
            </label>
          </div>
          {local && (
            <div className="grid gap-2 sm:grid-cols-2">
              {deviceSettings.map(({ key, label }) => (
                <label key={key} className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
                  {label}
                  <input type="checkbox" checked={draft[key]} className="h-4 w-4 accent-[var(--cn-accent)]"
                    onChange={(e) => setDraft({ ...draft, [key]: e.target.checked })} />
                </label>
              ))}
            </div>
          )}
          {notice}
          <Button variant="primary" size="sm" loading={busy} onClick={save}>保存安全策略</Button>
        </fieldset>
      </section>
      <ChangePin />
    </>
  );
}
