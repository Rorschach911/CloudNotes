import { Button, Input, useToast } from "@cloudnotes/ui";
import { FolderOpen, RotateCcw } from "lucide-react";
import { useEffect, useState } from "react";
import { formatDateTime } from "@/lib/format";
import { formatAppError, isTauriRuntime, localBackup, restoreVaultBackup, type LocalBackupStatus } from "@/lib/ipc";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { flushAllEditors } from "@/lib/editorRegistry";

interface Props {
  workspaceId: string;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  pickFile: (setter: (path: string) => void) => Promise<void>;
}

export function RestoreVaultPanel({ workspaceId, busy, setBusy, pickFile }: Props) {
  const { pushToast } = useToast();
  const [path, setPath] = useState("");
  const [password, setPassword] = useState("");
  const [join, setJoin] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [error, setError] = useState("");
  const [schedule, setSchedule] = useState<LocalBackupStatus | null>(null);
  const [hours, setHours] = useState(0);
  const [keep, setKeep] = useState(7);

  useEffect(() => {
    let active = true;
    void localBackup(workspaceId).then((current) => {
      if (!active) return;
      setSchedule(current);
      setHours(current.interval_hours);
      setKeep(current.keep);
    }).catch((err) => { if (active) setError(formatAppError(err)); });
    return () => { active = false; };
  }, [workspaceId]);

  const update = async (create: boolean) => {
    setBusy(true);
    setError("");
    try {
      if (create) await flushAllEditors(true);
      setSchedule(await localBackup(workspaceId, create ? null : [hours, keep], create));
      pushToast({ title: create ? "已创建并校验加密备份" : "备份计划已保存", variant: "success" });
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };

  const restore = async () => {
    if (!path.trim() || !password || busy) return;
    setRestoring(true);
    setBusy(true);
    setError("");
    setPassword("");
    try {
      const result = await restoreVaultBackup(path.trim(), password, join);
      setPath("");
      if (!isTauriRuntime()) return;
      try {
        await useWorkspaceStore.getState().loadWorkspaces();
      } catch {
        pushToast({ title: "恢复成功，重新解锁后可在工作空间列表查看", variant: "warning" });
        return;
      }
      pushToast({
        title: `恢复成功，已校验 ${result.blobsRestored} 个附件及缩略图文件`,
        description: join
          ? "请切换到恢复的工作空间，在云端同步中填写原服务地址、目录和凭据。"
          : "请在工作空间列表中打开恢复副本。",
        variant: "success",
      });
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setRestoring(false);
      setBusy(false);
    }
  };

  return (
    <section className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
      {schedule && (
        <>
          <h4 className="m-0 text-sm font-semibold">当前工作空间的定时加密备份</h4>
          <div className="flex flex-wrap items-end gap-2 text-xs">
            <label className="grid gap-1">
              备份频率
              <select value={hours} disabled={busy} onChange={(e) => setHours(Number(e.target.value))}
                className="h-8 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2">
                <option value={0}>关闭</option>
                {[1, 6, 12, 24, 168].map((h) => <option key={h} value={h}>每 {h} 小时</option>)}
              </select>
            </label>
            <label className="grid gap-1">
              保留份数
              <input type="number" min={1} max={90} value={keep} disabled={busy}
                className="h-8 w-20 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2"
                onChange={(e) => setKeep(Number(e.target.value))} />
            </label>
            <Button variant="secondary" size="sm" disabled={busy || !Number.isInteger(keep) || keep < 1 || keep > 90}
              onClick={() => void update(false)}>保存计划</Button>
            <Button variant="secondary" size="sm" disabled={busy} onClick={() => void update(true)}>立即备份</Button>
          </div>
          <p className="break-all text-xs text-[var(--cn-text-secondary)]">
            应用运行且空间解锁时执行，错过后会补做。新备份校验成功后才轮换旧文件。建议另存一份到其他设备。
            <br />{schedule.directory}
          </p>
          {schedule.last_failure && <p role="alert" className="text-xs text-[var(--cn-danger)]">
            上次备份失败（{formatDateTime(schedule.last_failure)}），请检查附件和磁盘空间。
          </p>}
          {schedule.files.length > 0 && <label className="grid gap-1 text-xs">
            从本机备份中选择
            <select disabled={busy} value={path} onChange={(e) => setPath(e.target.value)}
              className="h-8 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2">
              <option value="">请选择备份时间</option>
              {schedule.files.map((file) => <option value={file.path} key={file.path}>{formatDateTime(file.created_at)}</option>)}
            </select>
          </label>}
          <div className="border-t border-[var(--cn-border)]" />
        </>
      )}
      <h4 className="m-0 flex items-center gap-2 text-sm font-semibold text-[var(--cn-text-primary)]">
        <RotateCcw size={15} /> 恢复个人加密备份
      </h4>
      <div className="flex items-end gap-2">
        <Input
          label="备份文件"
          value={path}
          placeholder="选择 .cnote-vault 文件"
          disabled={busy}
          onChange={(e) => setPath(e.target.value)}
        />
        <Button variant="secondary" disabled={busy} leftIcon={<FolderOpen size={14} />}
          onClick={() => void pickFile(setPath)}>
          浏览
        </Button>
      </div>
      <Input label="来源保险库的完整 24 词、旧版主密码或工作空间独立密码" type="password" autoComplete="off"
        hint="恢复词请用空格分隔。" disabled={busy} value={password} onChange={(e) => setPassword(e.target.value)} />
      <label className="flex items-center gap-2 text-xs text-[var(--cn-text-primary)]">
        <input type="checkbox" checked={join} disabled={busy}
          className="accent-[var(--cn-accent)]" onChange={(e) => setJoin(e.target.checked)} />
        在新设备上加入原工作空间
      </label>
      <p className="text-xs leading-relaxed text-[var(--cn-text-secondary)]">
        {join
          ? "保留原工作空间 ID 和同步密钥。本机已有同一工作空间时将停止恢复。完成后需手动配置原 WebDAV 或 S3 服务。"
          : "新建独立副本，已有笔记和云端数据保持不变。共享空间改用本机 PIN，独立空间沿用备份时的独立密码。"}
      </p>
      {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
      <div className="flex justify-end">
        <Button variant="primary" size="sm" loading={restoring}
          disabled={busy || !path.trim() || !password} onClick={() => void restore()}>
          {restoring ? "正在校验并恢复…" : join ? "加入原工作空间" : "恢复为独立副本"}
        </Button>
      </div>
    </section>
  );
}
