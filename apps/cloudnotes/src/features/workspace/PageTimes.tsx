import type { PageNode } from "@cloudnotes/shared-types";
import { formatDateTime } from "@/lib/format";

export function PageTimes({ page }: { page: Pick<PageNode, "created_at" | "updated_at"> }) {
  return (
    <dl className="m-0 flex flex-wrap gap-x-5 gap-y-1 text-xs tabular-nums text-[var(--cn-text-muted)]">
      <div className="flex items-baseline gap-2">
        <dt>创建时间</dt>
        <dd className="m-0 text-[var(--cn-text-secondary)]">{formatDateTime(page.created_at)}</dd>
      </div>
      <div className="flex items-baseline gap-2">
        <dt>最后修改</dt>
        <dd className="m-0 text-[var(--cn-text-secondary)]">{formatDateTime(page.updated_at)}</dd>
      </div>
    </dl>
  );
}
