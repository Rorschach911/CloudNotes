import { Button, useToast } from "@cloudnotes/ui";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import React, { useEffect, useState } from "react";
import { nativeShell } from "@/lib/connection";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatAppError } from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";

const preference = "cloudnotes.check-updates";
let checked = false;

function automatic() {
  try { return window.localStorage.getItem(preference) === "on"; }
  catch { return false; }
}

export function DesktopUpdateNotice() {
  const { pushToast } = useToast();
  useEffect(() => {
    if (!nativeShell() || checked || !automatic()) return;
    checked = true;
    void invoke<boolean>("desktop_updates_enabled")
      .then((enabled) => enabled ? invoke<string | null>("check_desktop_update") : null)
      .then((version) => {
        if (version && useSecurityStore.getState().status?.lock_state === "unlocked") {
          pushToast({ title: "发现 CloudNotes " + version, description: "可在设置的「外观与存储」中安装。" });
        }
      }).catch(() => {});
  }, [pushToast]);
  return null;
}

export function DesktopUpdates() {
  const [version, setVersion] = useState("");
  const [available, setAvailable] = useState<string | null>(null);
  const [auto, setAuto] = useState(automatic);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  useEffect(() => {
    if (!nativeShell()) return;
    void invoke<boolean>("desktop_updates_enabled").then(async (enabled) => {
      if (enabled) setVersion(await getVersion());
    }).catch(() => {});
  }, []);
  if (!version) return null;

  const check = async () => {
    setBusy(true);
    setStatus("正在检查更新…");
    try {
      const next = await invoke<string | null>("check_desktop_update");
      setAvailable(next);
      setStatus(next ? "发现可用版本 " + next : "已是最新版本");
    } catch (cause) {
      setStatus(formatAppError(cause));
    } finally {
      setBusy(false);
    }
  };

  const install = async () => {
    if (!available) return;
    setBusy(true);
    try {
      setStatus("正在下载并校验更新签名…");
      await invoke("download_desktop_update", { version: available });
      if (useSecurityStore.getState().status?.lock_state !== "unlocked") return;
      setStatus("正在保存笔记…");
      try { await flushAllEditors(true); }
      catch { setStatus("有笔记未能保存，已暂停安装。请先处理保存错误。"); return; }
      if (useSecurityStore.getState().status?.lock_state !== "unlocked") return;
      setStatus("正在安装更新…");
      await invoke("install_desktop_update", { version: available });
    } catch (cause) {
      setStatus(formatAppError(cause));
      setAvailable(null);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <strong>桌面客户端 {version}</strong>
        {available
          ? <Button variant="primary" size="sm" loading={busy} onClick={() => void install()}>下载、安装并重启</Button>
          : <Button size="sm" loading={busy} onClick={() => void check()}>检查更新</Button>}
      </div>
      <label className="flex items-center gap-2 text-xs">
        <input type="checkbox" checked={auto} onChange={(e) => {
          try {
            window.localStorage.setItem(preference, e.target.checked ? "on" : "off");
            setAuto(e.target.checked);
          } catch { setStatus("系统禁止保存更新偏好。"); }
        }} />
        启动时自动检查更新，安装前由我确认
      </label>
      {status && <p role="status" className="text-xs">{status}</p>}
    </section>
  );
}
