import { Button } from "@cloudnotes/ui";
import { Fingerprint, Laptop, Smartphone, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import {
  biometricLabel,
  enrollRemoteBiometric,
  forgetRemoteBiometric,
  getBiometricCapability,
  getBiometricPrefs,
  getRemoteBiometric,
  isBiometricCanceled,
  revokeServerBiometricDevice,
  saveBiometricPrefs,
  type BiometricCapability,
  type RemoteBiometricInfo,
  type ServerBiometricDevice,
} from "@/lib/biometric";
import { nativeShell, remoteAddress } from "@/lib/connection";
import { formatDateTime } from "@/lib/format";
import { currentReplica, setOfflineBiometric } from "@/lib/offline";
import { currentWebUser } from "@/lib/web";
import { hint, section, useAction, useResource, useWebAccount } from "./shared";

const platformNames: Record<string, string> = {
  macos: "macOS",
  ios: "iOS",
  android: "Android",
  windows: "Windows",
  linux: "Linux",
};

/** 账号管理 → 登录方式中的“生物认证（指纹 / 面容）”管理卡片。 */
export function BiometricDevices() {
  const { user, update } = useWebAccount();
  const { busy, notice, run, clearNotice } = useAction();
  const devices = useResource<ServerBiometricDevice[]>("account/biometric");
  const address = remoteAddress();
  const isNative = nativeShell() && Boolean(address);
  const [cap, setCap] = useState<BiometricCapability | null>(null);
  const [localBinding, setLocalBinding] = useState<RemoteBiometricInfo | null>(null);
  const [prefs, setPrefs] = useState(() => getBiometricPrefs(address));

  useEffect(() => {
    if (!isNative || !address) return;
    let active = true;
    void Promise.all([getBiometricCapability(), getRemoteBiometric(address)]).then(([c, b]) => {
      if (!active) return;
      setCap(c);
      setLocalBinding(b);
    });
    return () => { active = false; };
  }, [isNative, address, user.id]);

  const boundHere = Boolean(localBinding && localBinding.user_id === user.id);
  const label = biometricLabel(cap);

  function enrollHere() {
    clearNotice();
    void run(async () => {
      const sessionUser = currentWebUser();
      if (!sessionUser || sessionUser.id !== user.id) {
        throw new Error("当前会话不可用，请重新登录后再试。");
      }
      try {
        const info = await enrollRemoteBiometric(sessionUser);
        setLocalBinding(info);
        setPrefs(getBiometricPrefs(address));
        await devices.refresh();
        update({ biometric_count: (devices.data?.length ?? 0) + 1 });
      } catch (err) {
        if (isBiometricCanceled(err)) return;
        throw err;
      }
    }, `已在本机开启${label}登录与 PIN 解锁。`);
  }

  function disableHere() {
    clearNotice();
    void run(async () => {
      await forgetRemoteBiometric(address, true);
      setLocalBinding(null);
      await devices.refresh();
    }, `已在本机停用并解绑${label}。`);
  }

  function revokeDevice(id?: string, all = false) {
    clearNotice();
    void run(async () => {
      const next = await revokeServerBiometricDevice(id, all);
      devices.setData(next);
      update({ biometric_count: next.length });
      if (all || (localBinding && localBinding.device_id === id)) {
        await forgetRemoteBiometric(address, false);
        setLocalBinding(null);
      }
    }, all ? "已吊销全部生物认证设备。" : "已吊销该设备的生物认证权限。");
  }

  function togglePinUnlock(checked: boolean) {
    const next = saveBiometricPrefs({ pinUnlock: checked }, address);
    setPrefs(next);
    if (currentReplica()) {
      void run(async () => {
        try {
          await setOfflineBiometric(checked);
        } catch (err) {
          if (isBiometricCanceled(err)) {
            setPrefs(saveBiometricPrefs({ pinUnlock: !checked }, address));
            return;
          }
          throw err;
        }
      }, checked ? "已启用生物认证解锁 PIN 码与离线缓存。" : "已关闭生物认证解锁 PIN 码。");
    }
  }

  function toggleAutoPrompt(checked: boolean) {
    setPrefs(saveBiometricPrefs({ autoPrompt: checked }, address));
  }

  return (
    <section className={section}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="m-0 flex items-center gap-1.5 text-sm font-semibold">
          <Fingerprint size={16} className="text-[var(--cn-accent)]" aria-hidden />
          生物认证（指纹 / 面容）
        </h3>
        {boundHere && (
          <span className="rounded-full bg-[var(--cn-accent-soft)] px-2 py-0.5 text-xs font-medium text-[var(--cn-accent)]">
            当前设备已开启
          </span>
        )}
      </div>
      <p className={hint}>
        仅在新设备首次登录后可开启。开启后，再次登录可直接通过指纹或面容认证（无需再输入密码、动态码或密钥），也可直接解锁 PIN 码与离线缓存。修改密码或使用 24 词恢复后会自动吊销全部设备。
      </p>

      {isNative ? (
        cap?.available ? (
          <div className="space-y-3 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="text-xs">
                <div className="font-medium text-[var(--cn-text-primary)]">
                  本机支持：{label}（{platformNames[cap.platform] ?? cap.platform}）
                </div>
                <div className="mt-0.5 text-[var(--cn-text-secondary)]">
                  {boundHere
                    ? `已绑定至账号 ${user.username}，退出登录仍保留快捷认证（可在登录页随时关闭切换账号）`
                    : "本机尚未绑定生物认证"}
                </div>
              </div>
              {boundHere ? (
                <Button variant="danger" size="sm" loading={busy} onClick={disableHere}>
                  停用本机生物认证
                </Button>
              ) : (
                <Button variant="primary" size="sm" loading={busy}
                  leftIcon={<Fingerprint size={14} />} onClick={enrollHere}>
                  开启{label}
                </Button>
              )}
            </div>

            {boundHere && (
              <div className="space-y-2 border-t border-[var(--cn-border)] pt-2.5 text-xs">
                <label className="flex cursor-pointer items-center justify-between gap-2">
                  <span>允许使用{label}解锁 PIN 码（含离线缓存）</span>
                  <input
                    type="checkbox"
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                    disabled={busy}
                    checked={prefs.pinUnlock}
                    onChange={(e) => togglePinUnlock(e.target.checked)}
                  />
                </label>
                <label className="flex cursor-pointer items-center justify-between gap-2">
                  <span>主动打开登录或回到锁屏窗口时自动弹出生物认证框</span>
                  <input
                    type="checkbox"
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                    disabled={busy}
                    checked={prefs.autoPrompt}
                    onChange={(e) => toggleAutoPrompt(e.target.checked)}
                  />
                </label>
              </div>
            )}
          </div>
        ) : (
          <p className={hint}>当前设备未检测到可用的指纹或面容认证硬件，请在系统设置中先录入生物特征。</p>
        )
      ) : (
        <p className={hint}>请在 macOS 或手机端 App 首次登录后开启本机生物认证；你仍可在下方查看并远程吊销已绑定的设备。</p>
      )}

      {devices.notice}
      {notice}

      {devices.data && devices.data.length > 0 && (
        <div className="space-y-2 pt-1">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-[var(--cn-text-secondary)]">
              已绑定的生物认证设备（{devices.data.length}）
            </span>
            {devices.data.length > 1 && (
              <Button variant="ghost" size="sm" disabled={busy} onClick={() => revokeDevice(undefined, true)}>
                吊销全部
              </Button>
            )}
          </div>
          <ul className="m-0 list-none space-y-2 p-0">
            {devices.data.map((dev) => {
              const isCurrent = localBinding?.device_id === dev.id;
              const Icon = dev.platform === "ios" || dev.platform === "android" ? Smartphone : Laptop;
              return (
                <li key={dev.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
                  <div className="flex min-w-0 items-center gap-2.5">
                    <Icon size={16} className="shrink-0 text-[var(--cn-text-secondary)]" aria-hidden />
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5 font-medium text-[var(--cn-text-primary)]">
                        <span className="break-all">{dev.name}</span>
                        <span className="text-[var(--cn-text-muted)]">· {platformNames[dev.platform] ?? dev.platform}</span>
                        {isCurrent && (
                          <span className="rounded bg-[var(--cn-accent-soft)] px-1.5 py-0.5 text-[10px] text-[var(--cn-accent)]">
                            当前设备
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 text-[var(--cn-text-muted)]">
                        绑定于 {formatDateTime(dev.created_at)}
                        {dev.last_used_at ? ` · 上次使用 ${formatDateTime(dev.last_used_at)}` : ""}
                      </div>
                    </div>
                  </div>
                  <Button variant="ghost" size="sm" disabled={busy}
                    leftIcon={<Trash2 size={13} />}
                    onClick={() => revokeDevice(dev.id)}>
                    吊销
                  </Button>
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </section>
  );
}
