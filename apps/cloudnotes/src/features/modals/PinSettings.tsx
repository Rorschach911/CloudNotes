import type { SecurityPolicy } from "@cloudnotes/shared-types";
import { Button } from "@cloudnotes/ui";
import { useState } from "react";
import { hint, section, useAction } from "@/features/account/shared";
import { NewPinFields, PinField, readNewPin } from "@/features/lock/PinFields";
import { WebLogoutButton } from "@/features/lock/WebSession";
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

export function PinSettings({ policy }: { policy: SecurityPolicy }) {
  const local = useSecurityStore((s) => s.isTauri);
  const updatePolicy = useSecurityStore((s) => s.updatePolicy);
  const [draft, setDraft] = useState(policy);
  const { run, busy, notice } = useAction();
  function save() {
    void run(async () => {
      const status = await updatePolicy({
        policy: {
          ...draft,
          pin_enabled: true,
          pin_format: "digits6",
          lock_on_startup: true,
          keychain_enabled: true,
          biometric_enabled: false,
          blind_quick_capture_when_locked: local && draft.blind_quick_capture_when_locked,
          immediate_deep_lock: local && draft.immediate_deep_lock,
        },
      });
      setDraft(status.policy);
    }, "安全策略已更新。");
  }

  return (
    <>
      <section className={section}>
        <div className="flex items-center justify-between">
          <h4 className="m-0 text-sm font-semibold">自动锁定</h4>
          {!local && <WebLogoutButton />}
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
