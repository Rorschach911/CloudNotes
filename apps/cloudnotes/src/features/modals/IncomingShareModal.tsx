import { Button, Modal, useToast } from "@cloudnotes/ui";
import type { AttachmentMeta } from "@cloudnotes/shared-types";
import React, { useEffect, useState } from "react";
import { nativeShell, remoteAddress, remoteSessionId } from "@/lib/connection";
import { applyCheckedBlockMutations, formatAppError, quickCaptureAppend, uploadAttachment } from "@/lib/ipc";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { iosShareBridge, type ShareBridge } from "@/lib/iosShare";

interface Offer { id: string; text: string; file: boolean }
interface Delivery { id: string; error?: string; data: string; name: string; mime: string }

// Mounted only in the unlocked app. Never persist shared content in browser storage.
export function IncomingShareModal() {
  const workspace = useWorkspaceStore((s) => s.workspaces.find((ws) => ws.id === s.activeWorkspaceId));
  const [offer, setOffer] = useState<Offer>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { pushToast } = useToast();
  const bridge = React.useMemo(() => {
    if (!nativeShell() || window.top !== window) return;
    if (["http://tauri.localhost", "https://tauri.localhost"].includes(window.location.origin)) {
      return (window as Window & { cloudNotesShare?: ShareBridge }).cloudNotesShare;
    }
    if (window.location.protocol === "tauri:" && window.location.host === "localhost" &&
        (/iPhone|iPad|iPod/.test(navigator.userAgent) || navigator.maxTouchPoints > 1)) {
      return iosShareBridge((cause) => pushToast({ title: formatAppError(cause), variant: "error" }));
    }
  }, [pushToast]);
  const workspaceId = workspace && !workspace.is_locked ? workspace.id : null;
  const submit = React.useRef<(() => void) | null>(null);

  useEffect(() => {
    if (!bridge || !workspaceId) return;
    let live = true;
    let current: Offer | null = null;
    let pageId: string | null = null;
    let attachment: AttachmentMeta | null = null;
    let pending = false;
    const session = remoteSessionId();
    const server = remoteAddress();
    const active = () => live && session === remoteSessionId() && server === remoteAddress()
      && useWorkspaceStore.getState().activeWorkspaceId === workspaceId;

    const save = async (item: Offer, delivery?: Delivery) => {
      if (!active()) return;
      const state = useWorkspaceStore.getState();
      try {
        let title = "收件箱";
        if (delivery) {
          if (delivery.error) throw new Error(delivery.error);
          if (delivery.data.length > 11_184_812) throw new Error("分享文件过大。");
          const name = delivery.name.replace(/[\\/\u0000-\u001f]/g, "_").trim().slice(0, 200);
          title = name && !/^\.+$/.test(name) ? name : "分享文件";
          const bytes = Uint8Array.from(atob(delivery.data), (c) => c.charCodeAt(0));
          const file = new File([bytes], title, { type: delivery.mime });
          if (!pageId) {
            const page = await state.createPage({ workspace_id: workspaceId, node_type: "document", title });
            pageId = page.id;
          }
          if (!active()) return;
          attachment ??= await uploadAttachment(file, workspaceId, pageId);
          if (!active()) return;
          const image = /^image\/(png|jpeg|webp|gif)$/i.test(attachment.mime_type);
          await applyCheckedBlockMutations({
            workspace_id: workspaceId, page_id: pageId, expected_hlcs: { [item.id]: null },
            mutations: [{
              kind: "upsert_block", id: item.id, parent_id: null, order_key: "V",
              block_type: image ? "image" : "file",
              plain_text: title, content_json: "[]",
              props_json: JSON.stringify({
                attachmentId: attachment.id, src: attachment.blob_uri, originalName: title,
                mimeType: attachment.mime_type, sizeBytes: attachment.size_bytes, caption: item.text,
              }),
            }],
          });
        } else {
          const result = await quickCaptureAppend({ workspace_id: workspaceId, target: "inbox", text: item.text });
          pageId = result.page_id;
        }
        if (!active()) return;
        bridge.postMessage("done:" + item.id);
        setOffer(undefined);
        if (pageId) useTabsStore.getState().openPage({ workspaceId, pageId, title });
        void state.loadPageTree(workspaceId).catch(() => {});
        pushToast({ title: "分享内容已保存", variant: "success" });
      } catch (cause) {
        if (active()) setError(formatAppError(cause));
      } finally {
        pending = false;
        if (live) setBusy(false);
      }
    };

    bridge.onmessage = ({ data }) => {
      if (!active()) return;
      const item = JSON.parse(data) as Delivery | Offer;
      if ("file" in item) {
        if (!item.file && !item.text) {
          useUiStore.getState().setQuickCaptureOpen(true);
          bridge.postMessage("done:" + item.id);
          return;
        }
        current = item;
        pageId = null;
        attachment = null;
        setError("");
        setOffer(item);
      } else if (current && pending && item.id === current.id) {
        void save(current, item);
      }
    };
    submit.current = () => {
      if (!active() || pending || !current) return;
      pending = true;
      setBusy(true);
      setError("");
      if (current.file) bridge.postMessage("read:" + current.id);
      else void save(current);
    };
    bridge.postMessage("watch");
    return () => {
      live = false;
      submit.current = null;
      bridge.postMessage("pause");
      bridge.onmessage = null;
      setBusy(false);
      setOffer(undefined);
    };
  }, [bridge, workspaceId, pushToast]);

  if (!bridge || !workspaceId || !offer) return null;
  const cancel = () => {
    if (busy) return;
    setOffer(undefined);
    bridge.postMessage("done:" + offer.id);
  };
  return (
    <Modal open size="sm" title="保存分享内容" onClose={cancel}
      footer={<div className="flex justify-end gap-2">
        <Button variant="ghost" disabled={busy} onClick={cancel}>取消</Button>
        <Button variant="primary" loading={busy} onClick={() => submit.current?.()}>确认保存</Button>
      </div>}>
      <div className="space-y-3 text-sm">
        <p>{remoteAddress() || "本机"} · {workspace?.name} · {offer.file ? "新建文件笔记" : "收件箱"}</p>
        {offer.text && <p className="max-h-44 overflow-auto whitespace-pre-wrap break-all">{offer.text}</p>}
        {offer.file && <p>确认后将读取一个文件并保存到所选工作区，文件上限为 8 MB。</p>}
        {error && <p role="alert" className="text-[var(--cn-danger)]">{error}</p>}
      </div>
    </Modal>
  );
}
