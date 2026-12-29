import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { flushAllEditors } from "@/lib/editorRegistry";
import { getPageTree, listTrash, trashPage } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { MoveToTrashDialog, moveToTrash } from "./MoveToTrashDialog";

vi.mock("@/lib/editorRegistry", () => ({ flushAllEditors: vi.fn() }));
vi.mock("@/lib/ipc", () => ({ trashPage: vi.fn(), getPageTree: vi.fn(), listTrash: vi.fn() }));

describe("move a page to trash", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useWorkspaceStore.setState({ activeWorkspaceId: "ws" });
    useTabsStore.getState().clearAll();
    const { openPage } = useTabsStore.getState();
    openPage({ workspaceId: "ws", pageId: "other", title: "保留" });
    openPage({ workspaceId: "ws", pageId: "parent", title: "文章" });
    openPage({ workspaceId: "ws", pageId: "child", title: "子文章", pane: "right" });
    vi.mocked(flushAllEditors).mockClear();
    vi.mocked(getPageTree).mockResolvedValue([]);
    vi.mocked(listTrash).mockResolvedValue([]);
  });

  it("asks for confirmation before moving a page and its children", () => {
    const html = renderToStaticMarkup(
      <MoveToTrashDialog workspaceId="ws" page={{ id: "parent", title: "文章" }} onClose={vi.fn()} />,
    );
    expect(html).toContain("「文章」");
    expect(html).toContain("子页面");
    expect(html).toContain("移至回收站");
    expect(html).toContain("取消");
    expect(trashPage).not.toHaveBeenCalled();
  });

  it("saves edits first and removes affected pages from tabs, split view and recents", async () => {
    vi.mocked(trashPage).mockResolvedValue(["parent", "child"]);
    await moveToTrash("ws", "parent");
    expect(flushAllEditors).toHaveBeenCalledWith(true);
    expect(flushAllEditors).toHaveBeenCalledBefore(vi.mocked(trashPage));
    expect(trashPage).toHaveBeenCalledWith("ws", "parent");
    expect(getPageTree).toHaveBeenCalledWith("ws");
    expect(listTrash).toHaveBeenCalledWith("ws");
    expect(useTabsStore.getState()).toMatchObject({
      activeTabId: "ws:other", activePane: "left", splitPageId: null, recentPageIds: ["other"],
      tabs: [{ pageId: "other" }],
    });
  });

  it("keeps the page open if saving or moving fails", async () => {
    vi.mocked(flushAllEditors).mockRejectedValueOnce(new Error("save failed"));
    await expect(moveToTrash("ws", "parent")).rejects.toThrow("save failed");
    expect(trashPage).not.toHaveBeenCalled();
    vi.mocked(trashPage).mockRejectedValueOnce(new Error("move failed"));
    await expect(moveToTrash("ws", "parent")).rejects.toThrow("move failed");
    expect(useTabsStore.getState()).toMatchObject({ activeTabId: "ws:parent", splitPageId: "child" });
  });

  it("cancels a pending move when the workspace changes during save", async () => {
    vi.mocked(flushAllEditors).mockImplementationOnce(async () => {
      useWorkspaceStore.setState({ activeWorkspaceId: "other" });
    });
    await expect(moveToTrash("ws", "parent")).resolves.toBe(false);
    expect(trashPage).not.toHaveBeenCalled();
  });
});
