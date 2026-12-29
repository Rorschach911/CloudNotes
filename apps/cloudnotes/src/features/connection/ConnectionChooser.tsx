import { Button, IconButton, Input } from "@cloudnotes/ui";
import {
  ArrowLeft, ArrowRight, CheckCircle2, ChevronRight, Cloud, HardDrive, Loader2,
  LockKeyhole, Server, ShieldAlert, Trash2,
} from "lucide-react";
import { useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { AppearanceMenu } from "@/features/lock/AppearanceMenu";
import { OfflineAccess } from "./OfflineAccess";
import "./connection.css";

interface ConnectionChooserProps {
  servers: string[];
  initialAddress: string;
  initialError?: string;
  onLocal: (auto: boolean) => Promise<void>;
  onConnect: (address: string, remember: boolean, auto: boolean) => Promise<void>;
  onTest: (address: string) => Promise<void>;
  onRemove: (address: string) => void | Promise<void>;
  onOffline?: () => void;
}

type Action = "local" | "test" | "connect" | "remove";

export function ConnectionChooser({
  servers, initialAddress, initialError, onLocal, onConnect, onTest, onRemove, onOffline,
}: ConnectionChooserProps) {
  const [remote, setRemote] = useState(Boolean(initialError && initialAddress));
  const [address, setAddress] = useState(initialAddress);
  const [remember, setRemember] = useState(true);
  const [auto, setAuto] = useState(false);
  const [pending, setPending] = useState<Action>();
  const [error, setError] = useState(initialError ?? "");
  const [tested, setTested] = useState(false);
  const busy = Boolean(pending);
  const url = address.trim();
  const http = /^http:/i.test(url);

  function resetNotice() {
    setError("");
    setTested(false);
  }

  function updateAddress(next: string) {
    setAddress(next);
    resetNotice();
  }

  async function run(action: Action, server = url) {
    if (busy || (action !== "local" && !server)) return;
    setPending(action);
    resetNotice();
    try {
      if (action === "remove") {
        await onRemove(server);
        if (url === server) updateAddress("");
      } else if (action === "local") {
        await onLocal(auto);
      } else if (action === "connect") {
        await onConnect(url, remember, remember && auto);
      } else {
        await onTest(url);
        setTested(true);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : "操作未完成，请重试。");
    } finally {
      setPending(undefined);
    }
  }

  const autoEnter = (
    <label className="cn-connection-check">
      <input type="checkbox" disabled={busy || (remote && !remember)}
        checked={auto} onChange={(event) => setAuto(event.target.checked)} />
      {remote ? "下次自动连接" : "下次自动进入所选模式"}
    </label>
  );

  return (
    <main className="cn-auth-screen cn-connection">
      <section className="cn-auth-card cn-connection-panel" aria-labelledby="cn-connection-title">
        <header className="flex items-center gap-2.5">
          {remote ? (
            <IconButton label="返回选择使用方式" size="lg" disabled={busy} onClick={() => {
              setRemote(false);
              resetNotice();
            }}>
              <ArrowLeft size={19} />
            </IconButton>
          ) : <CloudNotesLogo size={64} />}
          <div className="flex-1">
            <h1 id="cn-connection-title" className="m-0 text-xl font-semibold">
              {remote ? "连接服务器" : "CloudNotes"}
            </h1>
            <p className="cn-connection-note">
              {remote ? "使用 CloudNotes 服务器账号登录" : "选择使用方式"}
            </p>
          </div>
          <AppearanceMenu />
        </header>

        {!remote ? (
          <>
            <div className="grid gap-3">
              <button type="button" className="cn-connection-option" disabled={busy}
                onClick={() => void run("local")}>
                <span className="cn-connection-symbol"><HardDrive size={21} /></span>
                <span className="flex-1">
                  <strong>本地使用</strong>
                  <span className="cn-connection-note">在这台设备上保存笔记，可离线编辑</span>
                </span>
                {pending === "local"
                  ? <Loader2 size={18} className="animate-spin" /> : <ChevronRight size={18} />}
              </button>
              <button type="button" className="cn-connection-option" disabled={busy}
                onClick={() => { resetNotice(); setRemote(true); }}>
                <span className="cn-connection-symbol"><Cloud size={22} /></span>
                <span className="flex-1">
                  <strong>连接服务器</strong>
                  <span className="cn-connection-note">首次联网登录，普通空间可加密缓存到本机</span>
                </span>
                <ChevronRight size={18} />
              </button>
            </div>
            {error && <p role="alert" className="cn-connection-error">{error}</p>}
            <div>
              {autoEnter}
              <p className="cn-connection-note">两处笔记独立保存，切换模式不会自动迁移数据。</p>
            </div>
          </>
        ) : (
          <form noValidate className="grid min-w-0 gap-3" onSubmit={(event) => {
            event.preventDefault();
            void run("connect");
          }}>
            <Input label="服务器地址" type="url" inputMode="url" inputSize="lg" dir="ltr"
              autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} required
              placeholder="https://notes.example.com" value={address} disabled={busy}
              aria-describedby="cn-address-hint" onChange={(event) => updateAddress(event.target.value)}
              leftIcon={<Server size={16} />} />
            <p className="cn-connection-note" id="cn-address-hint">
              地址不含子路径。仅私网 IP 或 localhost 可用 HTTP，例如 http://192.168.1.10:18080。其他地址请用 HTTPS。
            </p>
            {http && (
              <p className="cn-connection-notice" role="status">
                <ShieldAlert size={17} />
                HTTP 会以明文传输密码和笔记，请仅在可信的局域网或 VPN 中使用。
              </p>
            )}
            <div className="flex flex-wrap gap-x-5">
              <label className="cn-connection-check">
                <input type="checkbox" checked={remember} disabled={busy} onChange={(event) => {
                  setRemember(event.target.checked);
                  if (!event.target.checked) setAuto(false);
                }} />
                记住地址
              </label>
              {autoEnter}
            </div>
            {error && <p role="alert" className="cn-connection-error">{error}</p>}
            {tested && (
              <p role="status" className="flex items-center gap-2 text-sm">
                <CheckCircle2 size={16} className="text-[var(--cn-success)]" />
                连接测试通过，可以登录。
              </p>
            )}
            <div className="cn-connection-actions">
              <Button size="lg" disabled={busy || !url} loading={pending === "test"}
                onClick={() => void run("test")}>测试连接</Button>
              <Button size="lg" type="submit" variant="primary" disabled={busy || !url}
                loading={pending === "connect"} rightIcon={<ArrowRight size={16} />}>前往登录</Button>
            </div>
            {servers.length > 0 && (
              <section className="mt-2 min-w-0 border-t border-[var(--cn-border)] pt-3">
                <h2 className="cn-connection-note">已保存的服务器</h2>
                <ul className="mt-1 max-h-40 overflow-y-auto">
                  {servers.map((server) => (
                    <li key={server} className="flex items-center gap-1">
                      <button type="button" disabled={busy} className="cn-saved-address" dir="ltr"
                        aria-pressed={url === server} onClick={() => updateAddress(server)}>
                        {/^https:/i.test(server) ? <LockKeyhole size={14} /> : <Server size={14} />}
                        <bdi>{server}</bdi>
                      </button>
                      <IconButton variant="danger" size="lg" label={`移除地址 ${server}`}
                        disabled={busy} onClick={() => void run("remove", server)}>
                        <Trash2 size={15} />
                      </IconButton>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </form>
        )}
        {onOffline && <OfflineAccess disabled={busy} onOpen={onOffline} />}
      </section>
    </main>
  );
}
