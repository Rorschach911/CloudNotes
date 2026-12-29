import { invoke } from "@tauri-apps/api/core";
import { message } from "@tauri-apps/plugin-dialog";
import { remoteAddress, remoteSessionId } from "./connection";
import { fileBase64, SESSION_ENDED, VAULT_LOCKED } from "./web";
import { pauseOffline } from "./offline";

export async function saveRemoteBackup(name: string, expectedSize: number) {
  const session = remoteSessionId();
  if (!session || !remoteAddress()) throw new Error("请重新登录服务器。");
  await invoke("remote_save_backup", { session, name, expectedSize });
}

// Only app-owned attachment URLs are eligible. Never forward an arbitrary
// download URL or a filesystem path from a document to the native layer.
const attachment = /^(?:cn-remote:\/\/localhost|https?:\/\/cn-remote\.localhost)\/([\w-]{1,128})\/[\w-]{1,128}\/[\w-]{1,128}$/;

async function saveAttachment(href: string, name: string, session: string, signal: AbortSignal) {
  const active = () => !signal.aborted && session === remoteSessionId() && Boolean(remoteAddress());
  if (!active()) throw new Error("登录会话已切换，请重新打开附件。");
  const response = await fetch(href, { cache: "no-store", redirect: "error", signal });
  if (!active()) return;
  if (response.status === 401 || response.status === 423) {
    if (response.status === 401 && pauseOffline("SESSION_EXPIRED")) throw new Error("请重新登录后下载此附件。");
    window.dispatchEvent(new Event(response.status === 401 ? SESSION_ENDED : VAULT_LOCKED));
    return;
  }
  if (response.status !== 200) throw new Error("附件下载失败，请重新打开附件。");
  const bytesBase64 = await fileBase64(new File([await response.blob()], name));
  if (active()) await invoke("remote_save_file", { name, bytesBase64 });
}

/** Intercept download anchors in both the note editor and the preview modal. */
export function installRemoteDownloads(): () => void {
  const controller = new AbortController();
  let busy = false;
  const download = (event: MouseEvent) => {
    if (event.defaultPrevented || !(event.target instanceof Element)) return;
    const link = event.target.closest<HTMLAnchorElement>("a[download][href]");
    if (!link) return;
    const match = attachment.exec(link.href);
    if (!match) return;
    event.preventDefault();
    if (busy) return;
    busy = true;
    void saveAttachment(link.href, link.download || "attachment.bin", match[1], controller.signal)
      .catch(async (error) => {
        if (controller.signal.aborted || error === "已取消保存。") return;
        const detail = error instanceof Error ? error.message : String(error);
        await message(detail, { title: "无法保存附件", kind: "error" });
      })
      .finally(() => { busy = false; });
  };
  document.addEventListener("click", download, true);
  return () => {
    controller.abort();
    document.removeEventListener("click", download, true);
  };
}
