import React, { useEffect, useState } from "react";
import { Button } from "@cloudnotes/ui";
import { formatDateTime } from "@/lib/format";
import { formatAppError, isTauriRuntime, safeInvoke } from "@/lib/ipc";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

type Device = { id: string; name: string; local: boolean; sequence: number; last_seen: number | null };
const stateName = { idle: "空闲", pushing: "上传中", pulling: "下载中", conflict_detected: "有冲突", error: "同步失败" };

export function DataCenter({ workspaceId }: { workspaceId: string }) {
  const native = isTauriRuntime();
  const sync = useWorkspaceStore(s => s.syncStatus);
  const setTab = useUiStore(s => s.setSettingsTab);
  const [devices, setDevices] = useState<Device[]>([]);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [notice, setNotice] = useState("");
  const downloadFiles = async () => {
    setDownloading(true);
    setNotice("");
    try {
      const count = await safeInvoke<number>("download_workspace_files", { workspaceId });
      setNotice(count ? "已补齐并校验 " + count + " 个文件" : "引用的附件和缩略图已全部在本机。");
    } catch (err) {
      setNotice("下载未完成，已下载的文件会保留。 " + formatAppError(err));
    } finally { setDownloading(false); }
  };
  const [refresh, setRefresh] = useState(0);
  const status = sync?.workspace_id === workspaceId ? sync : null;
  useEffect(() => {
    if (!native) return;
    let active = true;
    void safeInvoke<Device[]>("sync_devices", { workspaceId, rename: null }).then(
      data => { if (active) setDevices(data); },
      err => { if (active) setError(formatAppError(err)); });
    return () => { active = false; };
  }, [native, workspaceId, status?.last_synced_at, refresh]);
  const rename = async (id: string, value: string) => {
    if (saving) return;
    setSaving(true);
    setError("");
    try {
      setDevices(await safeInvoke<Device[]>("sync_devices", { workspaceId, rename: [id, value] }));
      setRefresh(n => n + 1);
    } catch (err) { setError(formatAppError(err)); }
    finally { setSaving(false); }
  };
  const jump = (id: string) => document.getElementById(id)?.scrollIntoView({ block: "start" });
  return <section className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-sidebar)] p-4 text-sm">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h3 className="text-base font-semibold">数据管理中心</h3>
      <span className="text-xs text-[var(--cn-text-muted)]">{!native ? "自托管服务器" :
        !status || status.provider === "none" ? "本地工作空间" :
          (status.provider === "web_dav" ? "WebDAV" : "S3") + " · " + stateName[status.state]}</span>
    </div>
    {native && status && status.provider !== "none" && <div className="flex flex-wrap gap-3 text-xs">
      <span>上次同步 {formatDateTime(status.last_synced_at)}</span>
      <span>待上传 {status.pending_ops_count} 条</span>
      <button className="text-[var(--cn-accent)]" onClick={() => setTab("sync")}>待处理冲突 {status.conflicts.length} 处</button>
    </div>}
    {status?.last_error && <p className="text-xs text-[var(--cn-danger)]">{status.last_error}</p>}
    <div className="flex flex-wrap gap-2">
      {native && <Button size="sm" onClick={() => setTab("sync")}>同步与加入设备</Button>}
      {native && status && status.provider !== "none" &&
        <Button size="sm" variant="secondary" loading={downloading} onClick={() => void downloadFiles()}>补齐本地附件</Button>}
      <Button size="sm" variant="secondary" onClick={() => jump("vault-backup")}>加密备份</Button>
      {native && <Button size="sm" variant="secondary" onClick={() => jump("vault-restore")}>备份计划与恢复</Button>}
      <Button size="sm" variant="secondary" onClick={() => jump("vault-migration")}>迁移工作空间</Button>
    </div>
    {notice && <p role="status" className="text-xs">{notice}</p>}
    {native && <details>
      <summary className="cursor-pointer text-xs">同步设备与本机备注（{devices.length}）</summary>
      {devices.map(device => <form key={device.id + device.name}
        className="mt-2 flex flex-wrap items-center gap-2 border-t border-[var(--cn-border)] pt-2 text-xs"
        onSubmit={e => { e.preventDefault(); void rename(device.id, String(new FormData(e.currentTarget).get("name") ?? "")); }}>
        <div className="min-w-0 flex-1">
          <div className="break-all">{device.local ? "本机" : "其他设备"} · {device.id}</div>
          <div className="text-[var(--cn-text-muted)]">已{device.local ? "上传" : "接收"}至第 {device.sequence} 包 · {formatDateTime(device.last_seen)}</div>
        </div>
        <input className="w-28 rounded border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-1.5"
          aria-label={"设备备注 " + device.id} name="name" maxLength={48} defaultValue={device.name} placeholder="本机备注" />
        <Button size="sm" type="submit" disabled={saving}>保存</Button>
      </form>)}
      <p className="mt-2 text-xs text-[var(--cn-text-muted)]">仅列出本机和已接收过数据的设备。设备丢失时，请到存储服务撤销对应的访问凭据。</p>
      {error && <p className="text-xs text-[var(--cn-danger)]" role="alert">{error}</p>}
    </details>}
  </section>;
}
