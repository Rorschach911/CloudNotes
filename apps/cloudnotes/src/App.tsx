import { BlockEditor } from "@cloudnotes/editor";
import { applyTheme } from "@cloudnotes/ui";
import { useEffect } from "react";

export default function App() {
  useEffect(() => {
    applyTheme("light");
  }, []);

  return (
    <main className="flex h-full w-full flex-col items-center justify-center p-6">
      <div className="max-w-md rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] p-6 shadow-sm">
        <h1 className="text-xl font-semibold">CloudNotes</h1>
        <p className="mt-2 text-sm text-[var(--cn-text-secondary)]">
          全平台默认全库加密个人云笔记底座初始化就绪。
        </p>
        <div className="mt-4">
          <BlockEditor
            workspaceId="bootstrap"
            pageId="welcome"
            blocks={[]}
            onMutations={() => {}}
          />
        </div>
      </div>
    </main>
  );
}
