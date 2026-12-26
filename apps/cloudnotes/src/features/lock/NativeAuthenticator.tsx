import { Button, Input, useToast } from "@cloudnotes/ui";
import { QRCodeSVG } from "qrcode.react";
import { type FormEvent, useEffect, useState } from "react";
import { authenticatorStatus, beginAuthenticator, formatAppError, updateAuthenticator } from "@/lib/ipc";
import { validPin } from "@/lib/password";

export function NativeAuthenticator() {
  const { pushToast } = useToast();
  const [enabled, setEnabled] = useState<boolean>();
  const [draft, setDraft] = useState<[string, string]>();
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void authenticatorStatus().then(setEnabled).catch((err) => setError(formatAppError(err)));
  }, []);

  function reset() {
    setPassword("");
    setCode("");
    setDraft(undefined);
    setError("");
  }

  useEffect(() => {
    if (!draft) return;
    const timer = window.setTimeout(() => {
      reset();
      setError("二维码已过期，请重新绑定。");
    }, 300_000);
    return () => window.clearTimeout(timer);
  }, [draft]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || enabled === undefined) return;
    setBusy(true);
    setError("");
    try {
      if (!enabled && !draft) {
        setDraft(await beginAuthenticator());
        return;
      }
      await updateAuthenticator(!enabled, password, code);
      setEnabled(!enabled);
      reset();
      pushToast({
        title: enabled ? "已解除本机 Authenticator 绑定" : "已启用本机二次认证",
        description: enabled ? undefined : "本次验证码已使用，下次解锁请等待新验证码。",
        variant: "success",
      });
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form onSubmit={(event) => void submit(event)}
      className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
      <h4 className="m-0 text-sm font-semibold">
        本机 Authenticator 二次认证{enabled === undefined ? "" : enabled ? " · 已启用" : " · 未启用"}
      </h4>
      <p className="text-xs text-[var(--cn-text-secondary)]">
        启用后，主密码、PIN 和生物识别解锁均需动态验证码。请先离线保管好 24 个恢复词。
        如丢失验证器，可使用恢复词重置主密码并解除本机绑定。
      </p>
      {draft && (
        <div className="flex flex-wrap items-center gap-4">
          <QRCodeSVG value={draft[1]} size={156} marginSize={4} title="Authenticator 绑定二维码" />
          <div className="min-w-0 flex-1 basis-40 space-y-2 text-xs">
            <p>请在 5 分钟内用 Authenticator 扫码，或手动输入下方密钥。请勿分享二维码和密钥。</p>
            <code className="select-all break-all">{draft[0]}</code>
          </div>
        </div>
      )}
      {(enabled || draft) && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Input label="当前主密码" type="password" autoComplete="current-password" value={password}
            onChange={(event) => setPassword(event.target.value)} />
          <Input label="Authenticator 动态验证码" inputMode="numeric" autoComplete="one-time-code"
            value={code} placeholder="6 位数字" maxLength={6}
            onChange={(event) => setCode(event.target.value.replace(/\D/g, ""))} />
        </div>
      )}
      {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
      <div className="flex justify-end gap-2">
        {draft && <Button type="button" variant="ghost" disabled={busy} onClick={reset}>取消</Button>}
        <Button type="submit" variant="primary" loading={busy}
          disabled={enabled === undefined || Boolean((enabled || draft) && (!password || !validPin(code)))}>
          {enabled ? "解除绑定" : draft ? "确认绑定" : "绑定 Authenticator"}
        </Button>
      </div>
    </form>
  );
}
