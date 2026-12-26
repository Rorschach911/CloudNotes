import type { EditorUploadResult } from "@cloudnotes/shared-types";
import type { JSONContent } from "@tiptap/react";
import type { EditorView } from "@tiptap/pm/view";
import { Fragment, Slice, type Node } from "@tiptap/pm/model";
import { ulid } from "ulid";

const VIDEO_FILE = /\.(?:mp4|m4v|mov|webm|mkv|avi|ogv|mpeg|mpg|3gp|flv|wmv)$/i;

export function uploadedMediaNode(
  upload: EditorUploadResult,
  asAttachment = false,
): JSONContent {
  const { attachmentId, blobUri: src, originalName, mimeType, sizeBytes } = upload;
  const attrs = { blockId: ulid(), attachmentId, src };
  // A picker "accept" filter is only a hint. Never route a local video to a player.
  if (!asAttachment && !VIDEO_FILE.test(originalName) && !mimeType.startsWith("video/")) {
    if (mimeType.startsWith("image/")) {
      return { type: "imageBlock", attrs: { ...attrs, caption: originalName, align: "center" } };
    }
    if (mimeType.startsWith("audio/") || mimeType === "application/pdf") {
      return {
        type: mimeType.startsWith("audio/") ? "audioBlock" : "pdfBlock",
        attrs: { ...attrs, title: originalName },
      };
    }
  }
  return { type: "fileBlock", attrs: { ...attrs, originalName, mimeType, sizeBytes: sizeBytes ?? 0 } };
}

export function isUploadedVideo(attrs: Record<string, unknown>): boolean {
  return Boolean(attrs.attachmentId) ||
    /^(?:cn-blob:|blob:|https?:\/\/cn-blob\.localhost\/|\/api\/blob\/)/i.test(String(attrs.src ?? ""));
}

export function videoAttachment(attrs: Record<string, unknown>) {
  return {
    attachmentId: attrs.attachmentId ?? null,
    src: String(attrs.src ?? ""),
    originalName: String(attrs.originalName || attrs.title || attrs.caption || "视频附件"),
    mimeType: String(attrs.mimeType || "video/*"),
    sizeBytes: Number(attrs.sizeBytes || 0),
    ...(attrs.caption ? { caption: String(attrs.caption) } : {}),
  };
}

type VideoSource = { type: "direct" | "embed"; url: string };

// Only construct iframe URLs from known provider IDs. In an ordinary paragraph
// an ambiguous link should stay a link. A dedicated video block also accepts
// extensionless direct streams (e.g. a signed CDN URL).
export function videoSource(raw: string, automatic = false): VideoSource | null {
  const value = raw.trim();
  if (!/^https?:\/\/[^\s\\]+$/i.test(value)) return null;
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return null;
  }
  const host = url.hostname;
  if (url.username || url.password || host === "cn-blob.localhost" ||
      host === "tauri.localhost" || /^\/api\/blob(?:\/|$)/i.test(url.pathname)) return null;
  if (["www.youtube.com", "youtube.com", "m.youtube.com", "youtu.be", "www.youtube-nocookie.com"].includes(host)) {
    const id = host === "youtu.be" ? url.pathname.slice(1)
      : url.pathname === "/watch" ? url.searchParams.get("v")
      : url.pathname.match(/^\/(?:embed|shorts|live)\/([^/]+)\/?$/)?.[1];
    if (!id || !/^[\w-]{11}$/.test(id)) return null;
    return { type: "embed", url: "https://www.youtube-nocookie.com/embed/" + id };
  }
  if (["bilibili.com", "www.bilibili.com", "m.bilibili.com", "player.bilibili.com"].includes(host)) {
    const id = url.pathname.match(/^\/video\/(BV\w{10}|av\d+)\/?$/)?.[1]
      ?? url.searchParams.get("bvid");
    if (!id || !/^(BV[A-Za-z0-9]{10}|av\d+)$/.test(id)) return null;
    const query = new URLSearchParams({ autoplay: "0" });
    if (id.startsWith("BV")) query.set("bvid", id);
    else query.set("aid", id.slice(2));
    const page = url.searchParams.get("p") ?? url.searchParams.get("page");
    if (page && /^[1-9]\d{0,3}$/.test(page)) query.set("page", page);
    return { type: "embed", url: "https://player.bilibili.com/player.html?" + query };
  }
  if (["vimeo.com", "www.vimeo.com", "player.vimeo.com"].includes(host)) {
    const id = url.pathname.match(/^\/(?:video\/)?(\d+)\/?$/)?.[1];
    if (!id) return null;
    return { type: "embed", url: "https://player.vimeo.com/video/" + id };
  }
  if (automatic && !VIDEO_FILE.test(url.pathname)) return null;
  return { type: "direct", url: url.href };
}

type MediaView = Pick<EditorView, "state" | "editable" | "isDestroyed" | "dispatch">;

function insertMedia(view: MediaView, nodes: Node[], position?: number) {
  const { state } = view;
  const end = state.doc.content.size;
  const at = position === undefined ? state.selection.to : Math.min(position, end);
  if (at >= end - 1) nodes.push(state.schema.nodes.paragraph.create());
  const slice = new Slice(Fragment.fromArray(nodes), 0, 0);
  const tr = position === undefined
    ? state.tr.replaceSelection(slice).scrollIntoView()
    : state.tr.replaceRange(at, at, slice);
  view.dispatch(tr);
}

export async function insertMediaFiles(
  view: MediaView,
  files: File[],
  upload: (file: File) => Promise<EditorUploadResult | null>,
  position?: number,
): Promise<void> {
  const nodes: Node[] = [];
  for (const file of files) {
    if (view.isDestroyed || !view.editable) return;
    const result = await upload(file);
    if (view.isDestroyed || !view.editable) return;
    if (result) nodes.push(view.state.schema.nodeFromJSON(uploadedMediaNode(result)));
  }
  // A second replaceSelectionWith would overwrite the selected first atom.
  if (nodes.length) insertMedia(view, nodes, position);
}

export function pasteVideoLink(view: MediaView, text: string): boolean {
  if (view.isDestroyed || !view.editable) return false;
  const { selection, schema } = view.state;
  const { parent } = selection.$from;
  if (!selection.empty || parent.type.name !== "paragraph" || parent.content.size > 0) return false;
  const src = text.trim();
  if (!src || !videoSource(src, true)) return false;
  const node = schema.nodes.videoBlock.create({ blockId: ulid(), src });
  insertMedia(view, [node]);
  return true;
}
