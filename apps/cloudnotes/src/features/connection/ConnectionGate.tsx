import { useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowLeftRight } from "lucide-react";
import { connect, disconnect, nativeShell, preferences, remoteAddress, remoteSessionId, savePreferences } from "@/lib/connection";
import { forgetRemoteBiometric } from "@/lib/biometric";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatAppError, lockClient } from "@/lib/ipc";
import { forgetLogin } from "@/lib/loginMemory";
import { installRemoteDownloads } from "@/lib/remoteSave";
import { logoutWeb, SESSION_ENDED } from "@/lib/web";
import { currentReplica, forgetOffline, lockOffline } from "@/lib/offline";
import { useSecurityStore } from "@/stores/securityStore";
import { ConnectionChooser } from "./ConnectionChooser";

async function enter(mode: "server" | "local", address: string, remember: boolean, auto: boolean) {
  const prefs = preferences();
  if (mode === "server") {
    const normalized = await connect(address, true);
    prefs.servers = prefs.servers.filter((s) => s !== normalized);
    if (remember) prefs.servers.unshift(normalized);
  }
  prefs.auto = auto && (mode === "local" || remember) ? mode : null;
  try {
    savePreferences(prefs);
  } catch {
    // Storage policy may deny localStorage. Manual access must still work.
    if (auto || (mode === "server" && remember)) {
      if (mode === "server") await disconnect();
      throw new Error("此设备无法保存设置，请取消记住地址和自动进入后重试。");
    }
  }
  useSecurityStore.setState({ isTauri: mode === "local" });
}

// One initialization even under StrictMode. A WebView reload must never inherit
// a previously unlocked local vault, or an implicit session on another server.
async function initialize() {
  await disconnect();
  const status = await invoke<{initialized: boolean; lock_state: string}>("get_security_status");
  if (status.initialized && status.lock_state !== "deep_locked") await lockClient(true);
  const { auto, servers } = preferences();
  if (auto) await enter(auto, servers[0] ?? "", true, true);
  return Boolean(auto);
}
let startup: Promise<boolean> | undefined;

export function ConnectionGate({ children }: { children: ReactNode }) {
  const [ready, setReady] = useState(!nativeShell());
  const [checking, setChecking] = useState(nativeShell);
  const [servers, setServers] = useState(() => nativeShell() ? preferences().servers : []);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!nativeShell()) return;
    let active = true;
    startup ??= initialize();
    void startup.then((ok) => { if (active) setReady(ok); }).catch((e) => {
      if (active) setError(formatAppError(e));
    }).finally(() => { if (active) setChecking(false); });
    return () => { active = false; };
  }, []);
  useEffect(() => {
    if (ready && remoteAddress()) return installRemoteDownloads();
  }, [ready]);
  if (checking) return <main className="grid h-full place-items-center" role="status">正在准备 CloudNotes…</main>;
  if (ready) return <>{children}</>;
  return <ConnectionChooser servers={servers} initialAddress={servers[0] ?? ""} initialError={error}
    onOffline={() => setReady(true)}
    onLocal={async (auto) => { await disconnect(); await enter("local", "", false, auto); setReady(true); }}
    onConnect={async (address, remember, auto) => { await enter("server", address, remember, auto); setReady(true); }}
    onTest={async (address) => { await connect(address, false); }}
    onRemove={async (address) => {
      await forgetLogin(address);
      await forgetRemoteBiometric(address, false).catch(() => {});
      const next = servers.filter((s) => s !== address);
      savePreferences({ servers: next, auto: null });
      setServers(next);
    }} />;
}

async function resetConnection() {
  try { savePreferences({ ...preferences(), auto: null }); }
  catch { /* Storage unavailable: there is no saved preference to restore. */ }
  await disconnect();
  // Reset all caches, editors, open tabs, timers and stale IPC listeners.
  window.location.reload();
}

export async function signInAgain() {
  await flushAllEditors(true);
  await lockOffline(false);
  window.dispatchEvent(new Event(SESSION_ENDED));
}

export async function logoutCurrentSession() {
  await flushAllEditors(true);
  const cache = currentReplica();
  if (cache) {
    if (cache.pending) throw new Error(`还有 ${cache.pending} 项修改待同步，请先同步。可锁定界面保留本机缓存。`);
    await forgetOffline();
    useSecurityStore.getState().handleLockEvent({ lock_state: "deep_locked", reason: "logout", lockout_until: null });
    try {
      await logoutWeb();
    } catch {
      // The encrypted replica is already gone. Drop the native credential
      // even if the server is unreachable or has already expired this session.
      if (remoteSessionId()) await resetConnection();
    }
    return;
  }
  if (!nativeShell() || remoteAddress()) {
    await logoutWeb();
    return;
  }
  // Local mode has no server session. Seal the vault before returning to the chooser.
  await lockClient(true);
  await resetConnection();
}

export function SwitchConnection() {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [offline, setOffline] = useState(false);
  if (!nativeShell()) return null;
  const address = remoteAddress();
  async function leave(force = false) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      if (!force) {
        await flushAllEditors(true);
        if (address && remoteSessionId()) {
          try {
            await logoutWeb();
          } catch (e) {
            if (remoteSessionId()) {
              setOffline(true);
              throw e;
            }
          }
        } else if (!address && useSecurityStore.getState().status?.initialized) {
          await lockClient(true);
        }
      }
      await lockOffline(false);
      await resetConnection();
    } catch (e) {
      setError(formatAppError(e));
      setBusy(false);
    }
  }
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 py-1 text-xs">
      <bdi className="min-w-0 break-all text-[var(--cn-text-secondary)]">{address ?? "本地使用"}</bdi>
      <button type="button" className="inline-flex min-h-8 items-center gap-1 text-[var(--cn-accent)]"
        onClick={() => void leave()} disabled={busy}>
        <ArrowLeftRight size={14} />{busy ? "正在切换…" : "切换模式或服务器"}
      </button>
      {error && <p role="alert" className="w-full text-[var(--cn-danger)]">{error}</p>}
      {offline && <div>服务器登出失败。断开会清除本机会话，未保存内容可能丢失，服务器上的会话仍需在登录设备中撤销。
        <button type="button" className="underline" disabled={busy} onClick={() => void leave(true)}>仍要断开</button>
      </div>}
    </div>
  );
}
