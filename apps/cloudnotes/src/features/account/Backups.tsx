import { Button, Input } from "@cloudnotes/ui";
import { Download } from "lucide-react";
import { remoteAddress } from "@/lib/connection";
import { formatBytes, formatDateTime } from "@/lib/format";
import { saveRemoteBackup } from "@/lib/remoteSave";
import { webPost } from "@/lib/web";
import { hint, row, section, useAction, useResource, useWebAccount } from "./shared";

interface Schedule {
  enabled: boolean;
  hour: number;
  minute: number;
  utc_offset_minutes: number;
  retain: number;
}

interface BackupStatus {
  schedule: Schedule;
  backups: { name: string; size: number; created_at: number }[];
  last_error?: string | null;
  next_run_at?: number | null;
}

function twoDigits(value: number) {
  return String(value).padStart(2, "0");
}

function utcLabel(value: number) {
  const minutes = Math.abs(value);
  return `UTC${value < 0 ? "-" : "+"}${twoDigits(Math.floor(minutes / 60))}:${twoDigits(minutes % 60)}`;
}

export function ServerBackups() {
  const { user } = useWebAccount();
  return user.admin ? <BackupPanel /> : null;
}

function BackupPanel() {
  const status = useResource<BackupStatus>("admin/backups");
  const { run, busy, notice } = useAction();
  const schedule = status.data?.schedule;
  const blocked = busy || status.loading;
  return (
    <section className={section}>
      <div className={row}>
        <h3 className="m-0 text-sm font-semibold">服务器备份</h3>
        <Button size="sm" disabled={blocked} onClick={() => void status.refresh()}>刷新</Button>
      </div>
      <p className={hint}>
        加密备份包含所有用户的保险库、账号和配置。请将备份下载到其他设备，并单独保管原始 CLOUDNOTES_KEY，离线恢复需要此密钥。
      </p>
      {status.notice}
      {status.data?.last_error && (
        <p role="alert" className="text-xs text-[var(--cn-danger)]">上次备份失败。{status.data.last_error}</p>
      )}
      {schedule && (
        <form className="space-y-3" key={JSON.stringify(schedule)}
          onSubmit={(event) => {
            event.preventDefault();
            const data = new FormData(event.currentTarget);
            const [hour, minute] = String(data.get("time")).split(":").map(Number);
            const next: Schedule = {
              enabled: data.has("enabled"), hour, minute,
              utc_offset_minutes: Number(data.get("offset")), retain: Number(data.get("retain")),
            };
            void run(async () => {
              status.setData(await webPost<BackupStatus>("admin/backups/configure", next));
            }, "备份设置已保存。");
          }}>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" name="enabled" defaultChecked={schedule.enabled} /> 每日自动备份
          </label>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <Input label="每天执行时间" type="time" name="time" required
              defaultValue={twoDigits(schedule.hour) + ":" + twoDigits(schedule.minute)} />
            <label className="flex flex-col gap-1 text-xs text-[var(--cn-text-secondary)]">
              固定时区
              <select name="offset" className="h-9 rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2"
                defaultValue={schedule.utc_offset_minutes}>
                {Array.from({ length: 105 }, (_, index) => index * 15 - 720).map((value) => (
                  <option key={value} value={value}>{utcLabel(value)}</option>
                ))}
              </select>
            </label>
            <Input label="保留份数" name="retain" type="number" min={1} max={90} step={1}
              required defaultValue={schedule.retain} />
          </div>
          <p className={hint}>手动和自动备份合计最多保留 90 份。每次成功备份后，系统会从最早的备份开始删除超出保留份数的文件。</p>
          <div className={row}>
            <Button size="sm" variant="primary" type="submit" disabled={blocked}>保存备份设置</Button>
            <span className={hint}>{status.data?.next_run_at
              ? `下次备份（本机时间） · ${formatDateTime(status.data.next_run_at)}`
              : "未安排自动备份"}</span>
          </div>
        </form>
      )}
      {notice}
      {status.data && (
        <>
          <div className={row + " border-t border-[var(--cn-border)] pt-3"}>
            <h4 className="m-0 text-sm font-medium">备份记录（{status.data.backups.length}）</h4>
            <Button disabled={blocked} size="sm" onClick={() => {
              void run(async () => {
                status.setData(await webPost<BackupStatus>("admin/backups/create"));
              }, "已创建服务器备份。");
            }}>立即备份</Button>
          </div>
          {busy && <p role="status" className={hint}>正在处理，请稍候…</p>}
          {status.data.backups.length === 0 && <p className={hint}>暂无备份。</p>}
          {status.data.backups.map(({ name, size, created_at }) => (
            <div className={row} key={name}>
              <div className="min-w-36 flex-1">
                <div className="text-sm">{formatDateTime(created_at)} · {formatBytes(size)}</div>
                <div className={hint + " break-all"}>{name}</div>
              </div>
              {remoteAddress() ? (
                <Button size="sm" leftIcon={<Download size={14} />} disabled={blocked}
                  onClick={() => void run(() => saveRemoteBackup(name, size), "已保存服务器备份。")}>
                  下载
                </Button>
              ) : (
                <a href={"/api/admin/backups/download/" + encodeURIComponent(name)} download={name}
                  className="inline-flex items-center gap-1 text-sm text-[var(--cn-accent)]">
                  <Download size={14} /> 下载
                </a>
              )}
            </div>
          ))}
        </>
      )}
    </section>
  );
}
