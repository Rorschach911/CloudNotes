import { Button, Input, useToast } from "@cloudnotes/ui";
import { save } from "@tauri-apps/plugin-dialog";
import { ArrowLeftRight } from "lucide-react";
import { useState } from "react";
import { exportTransfer, formatAppError, importTransfer, isTauriRuntime } from "@/lib/ipc";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { flushAllEditors } from "@/lib/editorRegistry";

export function TransferPanel({ workspaceId }: { workspaceId: string }) {
  const { pushToast } = useToast();
  const local = isTauriRuntime();
  const [file, setFile] = useState<File | null>(null);
  const [code, setCode] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const transfer = async () => {
    setBusy(true);
    setError("");
    try {
      if (local) {
        const path = await save({
          defaultPath: "CloudNotes.cnote-transfer",
          filters: [{ name: "CloudNotes", extensions: ["cnote-transfer"] }],
        });
        if (!path) return;
        await flushAllEditors(true);
        setCode(await exportTransfer(workspaceId, path));
      } else if (file) {
        await importTransfer(file, code.trim());
        setCode("");
        pushToast({ title: "迁移完成，请在工作空间列表查看新副本", variant: "success" });
        await useWorkspaceStore.getState().loadWorkspaces().catch(() => {
          pushToast({ title: "重新解锁后可刷新工作空间列表", variant: "info" });
        });
      }
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
      <h4 className="m-0 flex items-center gap-2 text-sm font-semibold">
        <ArrowLeftRight size={15} /> 本地与服务器迁移
      </h4>
      <p className="text-xs leading-relaxed text-[var(--cn-text-secondary)]">
        {local
          ? "制作当前工作空间的加密迁移包（最多 16 MiB），再登录目标服务器，进入数据管理导入。迁移不含未保存的草稿和同步凭据。"
          : "上传本地客户端生成的迁移包和迁移码，服务器将解密并创建由本账号 PIN 保护的副本。仅在可信服务器上使用，支持 HTTPS 或本机连接，最大 16 MiB。"}
        从服务器迁回本地时，请下载上方的加密归档，在本地模式恢复为独立副本。
      </p>
      {local ? code && (
        <div className="rounded-lg bg-[var(--cn-bg-surface)] p-3 text-xs">
          迁移码仅在当前窗口显示。请将它与文件分开保管。
          <code className="mt-2 block select-all break-all">{code}</code>
        </div>
      ) : (
        <>
          <input type="file" accept=".cnote-transfer" aria-label="加密迁移包" className="w-full text-xs"
            disabled={busy} onChange={(e) => setFile(e.target.files?.[0] ?? null)} />
          <Input type="password" label="迁移码" placeholder="CN-MOVE-…" autoComplete="off"
            disabled={busy} value={code} onChange={(e) => setCode(e.target.value)} />
        </>
      )}
      {error && <p role="alert" className="text-xs text-[var(--cn-danger)]">{error}</p>}
      <div className="flex justify-end">
        <Button size="sm" variant="secondary" loading={busy} disabled={busy || (!local && (!file || !code.trim()))}
          onClick={() => void transfer()}>{local ? "制作迁移包" : "导入到当前账号"}</Button>
      </div>
    </section>
  );
}
