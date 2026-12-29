import { Button, Input } from "@cloudnotes/ui";
import { webPost } from "@/lib/web";
import { CurrentPassword, hint, row, section, useAction, useResource } from "./shared";

interface HistoryPolicy {
  limit: number | null;
}

export function HistorySettings() {
  const policy = useResource<HistoryPolicy>("admin/history");
  const { run, busy, notice, clearNotice } = useAction();
  return (
    <section className={section}>
      <div className={row}>
        <h3 className="m-0 text-sm font-semibold">文档历史版本</h3>
        <Button size="sm" disabled={busy || policy.loading} onClick={() => {
          clearNotice();
          void policy.refresh();
        }}>刷新</Button>
      </div>
      <p className={hint}>所有服务器账号共用此设置。每篇文档单独计数，当前正文不计入上限。连续编辑时，每 5 分钟最多保存一次修改前的正文。</p>
      {policy.notice}
      {policy.data && (
        <form className="space-y-3" key={String(policy.data.limit)} onSubmit={(event) => {
          event.preventDefault();
          const form = event.currentTarget;
          const data = new FormData(form);
          const limit = Number(data.get("limit"));
          void run(async () => {
            const result = await webPost<HistoryPolicy>("admin/history", {
              limit, password: data.get("password"),
            });
            form.reset();
            policy.setData(result);
          }, "版本设置已保存。各工作区下次访问时将应用新上限。");
        }}>
          <p className={hint}>{policy.data.limit == null
            ? "尚未设置统一上限。目前每篇保留最近 100 个自动版本，其他版本不限数量。"
            : `目前每篇文档保留最近 ${policy.data.limit} 个版本。`}</p>
          <Input type="number" name="limit" label="每篇文档保留的版本数" min={1} max={1000}
            step={1} required defaultValue={policy.data.limit ?? 100} hint="可设置 1 至 1000 个版本" />
          <p className={hint}>保存后，自动、手动、恢复前和冲突处理前的版本将合并计数。超出上限的旧版本将永久删除，包括回收站中文档的历史版本。</p>
          <CurrentPassword />
          <Button type="submit" variant="primary" loading={busy} disabled={policy.loading}>保存版本设置</Button>
        </form>
      )}
      {notice}
    </section>
  );
}
