import { invoke } from "@tauri-apps/api/core";
import type { SecurityStatus, WorkspaceSummary } from "@cloudnotes/shared-types";
import { create } from "zustand";
import { nativeShell, remoteAddress, remoteSessionId } from "./connection";
import type { WebSessionUser } from "./web";

export interface OfflineProfile {
  id: string;
  address: string;
  pin: boolean;
  biometric?: boolean;
}

export interface OfflineStatus extends OfflineProfile {
  session: string;
  workspaces: WorkspaceSummary[];
  ready: string[];
  pending: number;
  conflicts: number;
  changed: string[];
  more: boolean;
  online: boolean;
  error?: string | null;
}

interface Unlocked {
  status: OfflineStatus;
  user: WebSessionUser;
  security: SecurityStatus;
}

interface OfflineState {
  status: OfflineStatus | null;
  locked: OfflineProfile | null;
  syncing: boolean;
  opening: boolean;
  localUnlock: boolean;
  failure: string | null;
  lastSynced: number | null;
}

export const useOffline = create<OfflineState>(() => ({
  status: null, locked: null, syncing: false, opening: false, localUnlock: false, failure: null, lastSynced: null,
}));

type Args = Record<string, unknown>;
const reads = new Set([
  "get_page_tree", "list_trash", "get_folder_items", "get_page_blocks", "get_page_draft",
  "get_snapshot_blocks", "get_backlinks", "get_block_preview", "list_page_snapshots",
  "list_tags", "list_page_tags", "list_databases", "get_database", "get_database_by_page_id",
  "get_row_database_context", "workspace_overview", "library_index", "search_history",
  "list_page_attachments", "get_attachment", "draft_cache_key", "list_sync_conflicts",
  "switch_workspace",
]);
const writes = new Set([
  "create_page", "move_page", "update_page_meta", "trash_page", "restore_page",
  "apply_block_mutations", "apply_checked_block_mutations", "save_page_draft", "delete_page_draft",
  "create_snapshot_copy", "create_page_snapshot", "restore_page_snapshot",
  "ingest_attachment_bytes", "delete_attachment", "quick_capture_append",
  "upsert_tag", "set_page_tags", "change_page_tag", "delete_tag",
  "create_database", "update_database", "create_database_field", "update_database_field",
  "delete_database_field", "create_database_view", "update_database_view", "delete_database_view",
  "create_database_row", "update_database_row", "delete_database_row",
  "record_page_visit", "update_workbench_preferences", "create_template_note", "update_canvas_position",
]);
const serverChanges = new Set([
  "create_workspace", "update_workspace", "move_page_cross_workspace", "purge_trash",
  "unlock_independent_workspace", "update_security_policy",
]);

export function usesReplica(status: OfflineStatus, cmd: string, args: Args) {
  if (cmd === "list_workspaces") return true;
  if (!status.ready.length) return false;
  if (cmd === "search_workspace") {
    const ids = (args.query as { workspace_ids?: string[] } | undefined)?.workspace_ids;
    return !ids?.length || ids.every(id => status.ready.includes(id));
  }
  if (cmd === "update_page_meta") {
    const input = args.input as { is_node_locked?: boolean | null; node_lock_meta_json?: string | null };
    if (input?.is_node_locked != null || input?.node_lock_meta_json != null) return false;
  }
  if (!reads.has(cmd) && !writes.has(cmd)) return false;
  const workspace = args.workspaceId ?? (args.input as { workspace_id?: string } | undefined)?.workspace_id;
  return typeof workspace === "string" && status.ready.includes(workspace);
}

export const needsLogin = (status: OfflineStatus) =>
  status.error === "SESSION_EXPIRED" || status.error === "LOCKED";

export function currentReplica() {
  const { status } = useOffline.getState();
  return status && status.address === remoteAddress() && status.session === remoteSessionId() ? status : null;
}

export function offlineProfiles() {
  return nativeShell() ? invoke<OfflineProfile[]>("offline_list") : Promise.resolve([]);
}

// A late response from a previous account or before a lock cannot republish decrypted data.
let epoch = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let rerun = false;
let catalogDirty = false;
let catalogChange = 0;
export const LOCAL_CACHE_LOCKED = "cloudnotes:offline-locked";

function reportLocalLock(err: unknown) {
  if (err === "LOCKED") window.dispatchEvent(new Event(LOCAL_CACHE_LOCKED));
  else useOffline.setState({ failure: String(err) });
}
function reset() {
  ++epoch;
  catalogDirty = false;
  clearTimeout(timer);
  rerun = false;
  useOffline.setState(useOffline.getInitialState());
}

function schedule(delay: number) {
  clearTimeout(timer);
  timer = setTimeout(() => void syncOffline(), delay);
}

function publish(status: OfflineStatus) {
  useOffline.setState({ status, failure: null, locked: null });
}

export async function openOffline(pin?: string) {
  const address = remoteAddress();
  const session = remoteSessionId();
  if (!nativeShell() || !address || !session || useOffline.getState().opening) return;
  const url = new URL(address);
  if (url.protocol !== "https:" && !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)) {
    useOffline.setState({ failure: "离线缓存需要 HTTPS 或本机回环地址。当前仅在线使用。" });
    return;
  }
  if (currentReplica() && !pin) return;
  const request = ++epoch;
  clearTimeout(timer);
  useOffline.setState({ opening: true, failure: null, syncing: false });
  try {
    const status = await invoke<OfflineStatus>("offline_open", { address, session, pin: pin ?? null });
    if (request !== epoch || address !== remoteAddress() || session !== remoteSessionId()) {
      if (status.id !== currentReplica()?.id) await invoke("offline_lock", { id: status.id });
      return;
    }
    publish(status);
    schedule(0);
  } catch (err) {
    if (request === epoch) useOffline.setState({ failure: String(err) });
  } finally {
    if (request === epoch) useOffline.setState({ opening: false });
  }
}

export async function unlockOffline(id: string, pin: string) {
  const request = ++epoch;
  const unlocked = await invoke<Unlocked>("offline_unlock", { id, pin });
  if (request !== epoch || unlocked.status.id !== id || unlocked.status.session !== unlocked.user.session_id) {
    await invoke("offline_lock", { id });
    throw new Error("本机账号已切换，请重试。");
  }
  useOffline.setState({ localUnlock: true });
  publish(unlocked.status);
  schedule(0);
  return unlocked;
}

export async function unlockOfflineBiometric(id: string) {
  const request = ++epoch;
  const unlocked = await invoke<Unlocked>("offline_unlock_biometric", { id });
  if (request !== epoch || unlocked.status.id !== id || unlocked.status.session !== unlocked.user.session_id) {
    await invoke("offline_lock", { id });
    throw new Error("本机账号已切换，请重试。");
  }
  useOffline.setState({ localUnlock: true });
  publish(unlocked.status);
  schedule(0);
  return unlocked;
}

export async function setOfflineBiometric(enabled: boolean) {
  const current = currentReplica();
  if (!current) throw new Error("本机缓存已关闭。");
  const request = epoch;
  const status = await invoke<OfflineStatus>("offline_set_biometric", { id: current.id, enabled });
  if (request === epoch) publish(status);
}

export async function setOfflinePin(pin: string) {
  const current = currentReplica();
  if (!current) throw new Error("本机缓存已关闭。");
  const request = epoch;
  const status = await invoke<OfflineStatus>("offline_set_pin", { id: current.id, pin });
  if (request === epoch) publish(status);
}

export async function lockOffline(remember = true) {
  const { status, locked } = useOffline.getState();
  const profile = status || locked;
  reset();
  if (remember && (profile?.pin || profile?.biometric)) {
    const { id, address, pin, biometric } = profile;
    useOffline.setState({ locked: { id, address, pin, biometric } });
  }
  if (status) await invoke("offline_lock", { id: status.id });
}

// The native side atomically refuses deletion while its outbox contains unacknowledged edits.
export async function forgetOffline() {
  const current = currentReplica();
  if (!current) return;
  await invoke("offline_forget", { id: current.id });
  reset();
}

export function pauseOffline(reason: "SESSION_EXPIRED" | "LOCKED") {
  const current = currentReplica();
  if (!current) return false;
  useOffline.setState({ status: { ...current, changed: [], error: reason } });
  return true;
}

export async function syncOffline() {
  const current = currentReplica();
  if (!current) return;
  const state = useOffline.getState();
  if (state.opening || state.syncing) {
    rerun = true;
    return;
  }
  clearTimeout(timer);
  const request = epoch;
  const change = catalogChange;
  rerun = false;
  useOffline.setState({ syncing: true });
  try {
    const status = await invoke<OfflineStatus>("offline_sync", { id: current.id });
    if (request !== epoch || currentReplica()?.id !== current.id) return;
    publish(status);
    if (status.online && !status.error && !status.more) {
      if (change === catalogChange) catalogDirty = false;
      useOffline.setState({ lastSynced: Date.now(), localUnlock: false });
    }
  } catch (err) {
    if (request === epoch) reportLocalLock(err);
  } finally {
    if (request === epoch) {
      useOffline.setState({ syncing: false });
      const active = currentReplica();
      if (active && !needsLogin(active)) {
        const more = active.online && !active.error && !useOffline.getState().failure && active.more;
        schedule(more ? 40 : rerun ? 1000 : 30_000);
      }
    }
  }
}

async function afterWrite(current: OfflineStatus, request: number) {
  if (!needsLogin(current)) schedule(1000);
  try {
    const status = await invoke<OfflineStatus>("offline_status", { id: current.id });
    if (request !== epoch) return;
    const active = currentReplica();
    if (active && (active.pending !== status.pending || active.conflicts !== status.conflicts)) {
      useOffline.setState({ status: { ...active, pending: status.pending, conflicts: status.conflicts, changed: [] } });
    }
  } catch (err) {
    if (request === epoch) reportLocalLock(err);
  }
}

export async function connectedRpc<T>(cmd: string, args: Args, server: () => Promise<T>): Promise<T> {
  const current = currentReplica();
  const request = epoch;
  if (current && usesReplica(current, cmd, args) &&
      !(cmd === "list_workspaces" && catalogDirty && current.online && !needsLogin(current))) {
    // Never replay a failed local write on the server. The replica owns its delivery.
    const result = await invoke<T>("offline_rpc", { id: current.id, cmd, args }).catch(err => {
      if (request === epoch && err === "LOCKED") reportLocalLock(err);
      throw err;
    });
    if (request !== epoch || currentReplica()?.id !== current.id) throw new Error("本机缓存已锁定。");
    if (writes.has(cmd)) void afterWrite(current, request);
    return result;
  }
  if (current && serverChanges.has(cmd) && current.pending && (cmd === "purge_trash" || cmd === "move_page_cross_workspace")) {
    throw new Error("请先同步本机修改，再执行永久删除或跨空间移动。");
  }
  const result = await server();
  if (request === epoch && current && (serverChanges.has(cmd) || writes.has(cmd))) {
    if (serverChanges.has(cmd)) {
      catalogDirty = true;
      ++catalogChange;
    }
    schedule(0);
  }
  return result;
}
