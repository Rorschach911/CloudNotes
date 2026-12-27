import type {
  AppError,
  ApplyBlockMutationsInput,
  ApplyBlockMutationsResult,
  AttachmentMeta,
  BackgroundRunConfig,
  BacklinkItem,
  BlockPreview,
  BlockRecord,
  CreateDatabaseFieldInput,
  CreateDatabaseInput,
  CreateDatabaseRowInput,
  CreateDatabaseViewInput,
  CreatePageInput,
  CreateWorkspaceInput,
  DatabaseFieldDef,
  DatabaseFullData,
  DatabaseMeta,
  DatabaseRowItem,
  DatabaseViewDef,
  ExportPageInput,
  ExportResult,
  FolderItemsResponse,
  ImportResult,
  InitMasterSecurityInput,
  InitMasterSecurityResult,
  LockState,
  McpServerStatus,
  MovePageCrossWorkspaceInput,
  MovePageInput,
  PageBlocksResponse,
  PageMeta,
  PageNode,
  PageSnapshotMeta,
  QuickCaptureTarget,
  RotateMasterPasswordInput,
  RotateMasterPasswordResult,
  RowDatabaseContext,
  SearchHit,
  SearchQuery,
  SecurityStatus,
  SyncConfigInput,
  SyncReport,
  SyncStateKind,
  SyncStatus,
  UnlockRecoveryInput,
  UpdateDatabaseFieldInput,
  UpdateDatabaseInput,
  UpdateDatabaseRowInput,
  UpdateDatabaseViewInput,
  UpdateMcpConfigInput,
  UpdatePageMetaInput,
  UpdateSecurityPolicyInput,
  UpdateWorkspaceInput,
  WorkspaceSummary,
} from "@cloudnotes/shared-types";
import { downloadWebExport, fileBase64, uploadTransfer, webPost } from "./web";
import { nativeShell, remoteAddress, remoteBlob } from "./connection";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

// ============================================================================
// Missing cn-core Types (not yet exported by @cloudnotes/shared-types)
// ============================================================================

export type { QuickCaptureTarget };

export interface TagItem {
  id: string;
  name: string;
  color: string;
  created_at: number;
}

export interface QuickCaptureInput {
  workspace_id?: string | null;
  target: QuickCaptureTarget;
  text: string;
}

export interface QuickCaptureResult {
  queued_blind: boolean;
  page_id: string | null;
  block_id: string | null;
}

export interface ExportMarkdownInput {
  workspace_id: string;
  root_page_id?: string | null;
  output_dir: string;
  use_wikilinks: boolean;
}

export interface ExportVaultBackupInput {
  workspace_id: string;
  output_file_path: string;
}

export interface ImportInput {
  workspace_id: string;
  target_parent_id?: string | null;
  source_path: string;
}

export interface IngestAttachmentPathInput {
  workspace_id: string;
  page_id: string;
  block_id?: string | null;
  file_path: string;
}

export interface SecurityLockChangedEvent {
  lock_state: LockState;
  reason: string;
  lockout_until: number | null;
}

export interface PageBlocksSyncedEvent {
  workspace_id: string;
  page_id: string;
  hlc: string;
  updated_block_ids: string[];
  source: string;
}

export interface PageTreeChangedEvent {
  workspace_id: string;
  affected_page_ids: string[];
}

export interface SyncProgressEvent {
  workspace_id: string;
  state: SyncStateKind;
  pushed_ops: number;
  pulled_ops: number;
  uploaded_blobs: number;
  conflicts_count: number;
  message: string;
}

export interface WorkspaceSwitchedEvent {
  workspace_id: string;
}

// ============================================================================
// Runtime Detection, Blob URL Resolution & Error Formatting
// ============================================================================

/** Whether commands use the local vault. In connected mode the bundled UI uses the Web API. */
export function isTauriRuntime(): boolean {
  return nativeShell() && !remoteAddress();
}

/**
 * Resolves `cn-blob://localhost/<ws>/<id>` URIs across platforms.
 * On Windows WebView2, custom protocols are served over `http://<scheme>.localhost/...`.
 * The Rust backend protocol handler accepts both formats seamlessly.
 */
export function resolveBlobUrl(uri: string): string {
  if (!uri) return uri;
  if (remoteAddress()) return remoteBlob(uri);
  if (!isTauriRuntime()) {
    return uri.replace(/^(?:cn-blob:\/\/localhost|http:\/\/cn-blob\.localhost)\//, "/api/blob/");
  }
  if (
    typeof navigator !== "undefined" &&
    /Windows|Android/.test(navigator.userAgent) &&
    uri.startsWith("cn-blob://localhost/")
  ) {
    return `${window.location.protocol}//cn-blob.localhost/${uri.slice("cn-blob://localhost/".length)}`;
  }
  return uri;
}

export function parseAppError(err: unknown): AppError | null {
  if (!err) return null;
  if (typeof err === "object" && "code" in err && typeof (err as { code: unknown }).code === "string") {
    return err as AppError;
  }
  if (typeof err === "string") {
    try {
      const parsed: unknown = JSON.parse(err);
      if (
        parsed &&
        typeof parsed === "object" &&
        "code" in parsed &&
        typeof (parsed as { code: unknown }).code === "string"
      ) {
        return parsed as AppError;
      }
    } catch {
      return null;
    }
  }
  return null;
}

export function formatAppError(err: unknown): string {
  const parsed = parseAppError(err);
  if (parsed) {
    switch (parsed.code) {
      case "NotInitialized":
        return "应用安全加密底座尚未初始化，请先完成首次引导设置。";
      case "ClientLocked":
        return parsed.detail.mode === "deep"
          ? "应用已进入深度锁定状态，需要重新验证身份。"
          : "应用已快速锁定，请输入 PIN 或通过生物识别解锁。";
      case "WorkspaceLocked":
        return "该独立加密工作空间尚未解锁，请先输入其独立密码。";
      case "InvalidCredentials":
        if (!isTauriRuntime()) return "验证失败，请检查密码或恢复词。";
        return `凭据错误，剩余尝试次数：${parsed.detail.remaining_attempts} 次`;
      case "LockoutCooldown":
        return `错误次数过多，安全冷却中，请 ${parsed.detail.retry_after_sec} 秒后再试。`;
      case "PinDisabledRequireMaster":
        return "PIN 连续输错 10 次已被暂时禁用，请使用主密码或 24 词恢复套件解锁。";
      case "CryptoIntegrityFailed":
        return `加密完整性校验失败：${parsed.detail}`;
      case "NotFound":
        return `未找到目标资源：${parsed.detail}`;
      case "BlockConflict":
        return "同一段内容已在其他窗口或设备上修改，请比较两个版本。";
      case "SyncTransportError":
        return `云同步传输失败：${parsed.detail}`;
      case "IoError":
        return `文件系统读写失败：${parsed.detail}`;
      case "InvalidInput":
        return `输入参数无效：${parsed.detail}`;
      case "StorageError":
        return `加密数据库错误：${parsed.detail}`;
    }
  }

  if (err instanceof Error) {
    return err.message;
  }
  if (typeof err === "string") {
    return err;
  }
  return "发生未知错误，请重试。";
}

export async function safeInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriRuntime()) {
    return webPost<T>("rpc/" + cmd, args);
  }
  return invoke<T>(cmd, args);
}

// ============================================================================
// Public Commands
// ============================================================================

export function getSecurityStatus(): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("get_security_status", {});
}

export function initMasterSecurity(
  input: InitMasterSecurityInput,
): Promise<InitMasterSecurityResult> {
  return safeInvoke<InitMasterSecurityResult>("init_master_security", { input });
}

export function lockClient(deep: boolean): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("lock_client", { deep });
}

export interface NativeVerification {
  id: string;
  answer: string;
  code: string;
}

export function loginChallenge(): Promise<{ id: string; image: string }> {
  return invoke("login_challenge");
}

export function authenticatorStatus(): Promise<boolean> {
  return invoke("authenticator_status");
}

export function beginAuthenticator(): Promise<[string, string]> {
  return invoke("begin_authenticator");
}

export function updateAuthenticator(bind: boolean, masterPassword: string, code: string): Promise<void> {
  return invoke(bind ? "bind_authenticator" : "disable_authenticator", { masterPassword, code });
}

export function unlockWithPin(pin: string, verification?: NativeVerification): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("unlock_with_pin", { pin, verification });
}

export function unlockWithPassword(masterPassword: string, verification?: NativeVerification): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("unlock_with_password", { masterPassword, verification });
}

export function unlockWithBiometric(reason?: string | null, verification?: NativeVerification): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("unlock_with_biometric", { reason: reason ?? null, verification });
}

export function unlockWithRecoveryKit(input: UnlockRecoveryInput, verification?: NativeVerification): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("unlock_with_recovery_kit", { input, verification });
}

export function quickCaptureAppend(input: QuickCaptureInput): Promise<QuickCaptureResult> {
  return safeInvoke<QuickCaptureResult>("quick_capture_append", { input });
}

// ============================================================================
// Security & Workspaces [Unlocked]
// ============================================================================

export function updateSecurityPolicy(input: UpdateSecurityPolicyInput): Promise<SecurityStatus> {
  return safeInvoke<SecurityStatus>("update_security_policy", { input });
}

export function getBackgroundConfig(): Promise<BackgroundRunConfig> {
  return safeInvoke<BackgroundRunConfig>("get_background_config", {});
}

export function updateBackgroundConfig(input: BackgroundRunConfig): Promise<BackgroundRunConfig> {
  return safeInvoke<BackgroundRunConfig>("update_background_config", { input });
}

export function rotateMasterPassword(
  input: RotateMasterPasswordInput,
): Promise<RotateMasterPasswordResult> {
  return safeInvoke<RotateMasterPasswordResult>("rotate_master_password", { input });
}

export function listWorkspaces(): Promise<WorkspaceSummary[]> {
  return safeInvoke<WorkspaceSummary[]>("list_workspaces", {});
}

export function createWorkspace(input: CreateWorkspaceInput): Promise<WorkspaceSummary> {
  return safeInvoke<WorkspaceSummary>("create_workspace", { input });
}

export function updateWorkspace(input: UpdateWorkspaceInput): Promise<WorkspaceSummary> {
  return safeInvoke<WorkspaceSummary>("update_workspace", { input });
}

export function switchWorkspace(workspaceId: string): Promise<WorkspaceSummary> {
  return safeInvoke<WorkspaceSummary>("switch_workspace", { workspaceId });
}

export function unlockIndependentWorkspace(
  workspaceId: string,
  password: string,
): Promise<WorkspaceSummary> {
  return safeInvoke<WorkspaceSummary>("unlock_independent_workspace", { workspaceId, password });
}

export function movePageCrossWorkspace(input: MovePageCrossWorkspaceInput): Promise<PageMeta> {
  return safeInvoke<PageMeta>("move_page_cross_workspace", { input });
}

// ============================================================================
// Pages & Folders [Unlocked]
// ============================================================================

export function getPageTree(workspaceId: string): Promise<PageNode[]> {
  return safeInvoke<PageNode[]>("get_page_tree", { workspaceId });
}

export function listTrash(workspaceId: string): Promise<PageNode[]> {
  return safeInvoke<PageNode[]>("list_trash", { workspaceId });
}

export function createPage(input: CreatePageInput): Promise<PageMeta> {
  return safeInvoke<PageMeta>("create_page", { input });
}

export function movePage(input: MovePageInput): Promise<PageMeta> {
  return safeInvoke<PageMeta>("move_page", { input });
}

export function updatePageMeta(input: UpdatePageMetaInput): Promise<PageMeta> {
  return safeInvoke<PageMeta>("update_page_meta", { input });
}

export function trashPage(workspaceId: string, pageId: string): Promise<string[]> {
  return safeInvoke<string[]>("trash_page", { workspaceId, pageId });
}

export function restorePage(workspaceId: string, pageId: string): Promise<string[]> {
  return safeInvoke<string[]>("restore_page", { workspaceId, pageId });
}

export function purgeTrash(workspaceId: string, pageIds?: string[] | null): Promise<number> {
  return safeInvoke<number>("purge_trash", { workspaceId, pageIds: pageIds ?? null });
}

export function getFolderItems(workspaceId: string, folderId: string): Promise<FolderItemsResponse> {
  return safeInvoke<FolderItemsResponse>("get_folder_items", { workspaceId, folderId });
}

// ============================================================================
// Blocks, Backlinks & Snapshots [Unlocked]
// ============================================================================

export function getPageBlocks(workspaceId: string, pageId: string): Promise<PageBlocksResponse> {
  return safeInvoke<PageBlocksResponse>("get_page_blocks", { workspaceId, pageId });
}

export function applyBlockMutations(
  input: ApplyBlockMutationsInput,
): Promise<ApplyBlockMutationsResult> {
  return safeInvoke<ApplyBlockMutationsResult>("apply_block_mutations", { input });
}

export function applyCheckedBlockMutations(
  input: ApplyBlockMutationsInput & {
    expected_hlcs: Record<string, string | null>;
    resolving_conflict?: boolean;
  },
): Promise<ApplyBlockMutationsResult> {
  return safeInvoke("apply_checked_block_mutations", { input });
}

export interface PageDraft {
  id: string;
  base_hlc: string;
  doc_json: string;
}

type DraftPane = "left" | "right";
let browserDraftClient: string | undefined;
function draftClient(pane: DraftPane) {
  if (isTauriRuntime()) return "native-" + pane;
  // Only a random client identifier crosses sessions. Draft content stays in SQLCipher.
  if (!browserDraftClient) {
    const key = "cloudnotes.draft-client";
    const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
    try {
      browserDraftClient = window.localStorage.getItem(key) || id;
      window.localStorage.setItem(key, browserDraftClient);
    } catch {
      browserDraftClient = id;
    }
  }
  return browserDraftClient + "-" + pane;
}

export function getPageDraft(workspaceId: string, pageId: string, pane: DraftPane = "left"): Promise<PageDraft | null> {
  return safeInvoke("get_page_draft", { workspaceId, pageId, clientId: draftClient(pane) });
}

export function savePageDraft(workspaceId: string, pageId: string, draft: PageDraft, pane: DraftPane = "left"): Promise<void> {
  return safeInvoke("save_page_draft", { workspaceId, pageId, clientId: draftClient(pane), draft });
}

export function deletePageDraft(workspaceId: string, pageId: string, id: string, pane: DraftPane = "left"): Promise<void> {
  return safeInvoke("delete_page_draft", { workspaceId, pageId, clientId: draftClient(pane), id });
}

export function getSnapshotBlocks(workspaceId: string, pageId: string, snapshotId: string): Promise<BlockRecord[]> {
  return safeInvoke("get_snapshot_blocks", { workspaceId, pageId, snapshotId });
}

export function createSnapshotCopy(workspaceId: string, pageId: string, snapshotId: string): Promise<PageMeta> {
  return safeInvoke("create_snapshot_copy", { workspaceId, pageId, snapshotId });
}

export function getBacklinks(
  workspaceId: string,
  targetPageId: string,
  targetBlockId?: string | null,
): Promise<BacklinkItem[]> {
  return safeInvoke<BacklinkItem[]>("get_backlinks", {
    workspaceId,
    targetPageId,
    targetBlockId: targetBlockId ?? null,
  });
}

export function getBlockPreview(workspaceId: string, targetBlockId: string): Promise<BlockPreview> {
  return safeInvoke<BlockPreview>("get_block_preview", { workspaceId, targetBlockId });
}

export function listPageSnapshots(
  workspaceId: string,
  pageId: string,
): Promise<PageSnapshotMeta[]> {
  return safeInvoke<PageSnapshotMeta[]>("list_page_snapshots", { workspaceId, pageId });
}

export function createPageSnapshot(
  workspaceId: string,
  pageId: string,
  reason?: string | null,
): Promise<PageSnapshotMeta> {
  return safeInvoke<PageSnapshotMeta>("create_page_snapshot", {
    workspaceId,
    pageId,
    reason: reason ?? null,
  });
}

export function restorePageSnapshot(
  workspaceId: string,
  pageId: string,
  snapshotId: string,
  preview: BlockRecord[],
): Promise<PageBlocksResponse> {
  const expectedHlcs = Object.fromEntries(preview.map(b => [b.id, b.hlc]));
  return safeInvoke<PageBlocksResponse>("restore_page_snapshot", { workspaceId, pageId, snapshotId, expectedHlcs });
}

// ============================================================================
// Attachments [Unlocked]
// ============================================================================

export function ingestAttachmentPath(input: IngestAttachmentPathInput): Promise<AttachmentMeta> {
  return safeInvoke<AttachmentMeta>("ingest_attachment_path", { input });
}

export async function uploadAttachment(file: File, workspaceId: string, pageId: string): Promise<AttachmentMeta> {
  const input = {
    workspace_id: workspaceId,
    page_id: pageId,
    block_id: null,
    original_name: file.name,
    mime_type: file.type || null,
    ...(isTauriRuntime()
      ? { bytes: Array.from(new Uint8Array(await file.arrayBuffer())) }
      : { bytes_base64: await fileBase64(file) }),
  };
  return safeInvoke<AttachmentMeta>("ingest_attachment_bytes", { input });
}

export function openAttachmentExternal(workspaceId: string, attachmentId: string): Promise<string> {
  return safeInvoke<string>("open_attachment_external", { workspaceId, attachmentId });
}

// ============================================================================
// Search & Tags [Unlocked]
// ============================================================================

export function searchWorkspace(query: SearchQuery): Promise<SearchHit[]> {
  return safeInvoke<SearchHit[]>("search_workspace", { query });
}

export function listTags(workspaceId: string): Promise<TagItem[]> {
  return safeInvoke<TagItem[]>("list_tags", { workspaceId });
}

export function upsertTag(
  workspaceId: string,
  name: string,
  color: string,
  id?: string | null,
): Promise<TagItem> {
  return safeInvoke<TagItem>("upsert_tag", {
    workspaceId,
    id: id ?? null,
    name,
    color,
  });
}

export function setPageTags(
  workspaceId: string,
  pageId: string,
  tagIds: string[],
): Promise<TagItem[]> {
  return safeInvoke<TagItem[]>("set_page_tags", { workspaceId, pageId, tagIds });
}

export function listPageTags(workspaceId: string): Promise<Record<string, TagItem[]>> {
  return safeInvoke("list_page_tags", { workspaceId });
}

export function changePageTag(workspaceId: string, pageId: string, tagId: string, assigned: boolean): Promise<TagItem[]> {
  return safeInvoke("change_page_tag", { workspaceId, pageId, tagId, assigned });
}

// ============================================================================
// Sync & Port [Unlocked]
// ============================================================================

export function configureSync(input: SyncConfigInput): Promise<SyncStatus> {
  return safeInvoke<SyncStatus>("configure_sync", { input });
}

export async function joinCloudWorkspace(input: SyncConfigInput, password: string) {
  // Only the local native service may receive the original vault password.
  if (!isTauriRuntime()) throw new Error("请切换到本地模式后再加入云端工作空间。");
  return invoke<SyncReport>("join_cloud_workspace", { input, password });
}

export function testSyncConnection(input: SyncConfigInput): Promise<string> {
  return safeInvoke<string>("test_sync_connection", { input });
}

export function triggerSync(workspaceId: string): Promise<SyncReport> {
  return safeInvoke<SyncReport>("trigger_sync", { workspaceId });
}

export function getSyncStatus(workspaceId: string): Promise<SyncStatus> {
  return safeInvoke<SyncStatus>("get_sync_status", { workspaceId });
}

export function exportMarkdown(input: ExportMarkdownInput): Promise<ExportResult> {
  if (!isTauriRuntime()) return downloadWebExport("export_markdown", input);
  return safeInvoke<ExportResult>("export_markdown", { input });
}

export function exportPageDocument(input: ExportPageInput): Promise<ExportResult> {
  if (!isTauriRuntime()) return downloadWebExport("export_page_document", input);
  return safeInvoke<ExportResult>("export_page_document", { input });
}

export function exportVaultBackup(input: ExportVaultBackupInput): Promise<ExportResult> {
  if (!isTauriRuntime()) return downloadWebExport("export_vault_backup", input);
  return safeInvoke<ExportResult>("export_vault_backup", { input });
}

export async function restoreVaultBackup(backupPath: string, password: string, joinSync = false) {
  // The original vault password must never be sent to a web server.
  if (!isTauriRuntime()) throw new Error("请在客户端切换到本地模式后再恢复备份。");
  const [workspaceId, blobsRestored] = await invoke<[string, number]>("restore_vault_backup", {
    backupPath, password, joinSync,
  });
  return { workspaceId, blobsRestored };
}

export interface LocalBackupStatus {
  interval_hours: number;
  keep: number;
  directory: string;
  last_failure: number | null;
  files: { path: string; created_at: number }[];
}

export async function localBackup(workspaceId: string, schedule: [number, number] | null = null, create = false) {
  if (!isTauriRuntime()) throw new Error("本机定时备份只适用于本地模式。");
  return invoke<LocalBackupStatus>("local_backup", { workspaceId, schedule, create });
}

export async function exportTransfer(workspaceId: string, output: string) {
  if (!isTauriRuntime()) throw new Error("请在本地模式制作迁移包。");
  return invoke<string>("export_transfer", { workspaceId, output });
}

export async function importTransfer(file: File, code: string) {
  if (isTauriRuntime()) throw new Error("请在服务器模式导入迁移包。");
  if (!/^CN-MOVE-[0-9a-f]{32}$/.test(code) || !/\.cnote-transfer$/i.test(file.name)) {
    throw new Error("请选择 .cnote-transfer 文件并填写迁移码。请勿输入主密码。");
  }
  if (!file.size || file.size > 16 * 1024 * 1024) throw new Error("迁移包不能为空，且不能超过 16 MiB。");
  const origin = remoteAddress() || window.location.origin;
  const url = new URL(origin);
  if (url.protocol !== "https:" && !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)) {
    throw new Error("迁移需要 HTTPS 或本机服务器连接。");
  }
  return uploadTransfer(file, code, () => origin === (remoteAddress() || window.location.origin));
}

export function importMarkdownFolder(input: ImportInput): Promise<ImportResult> {
  return safeInvoke<ImportResult>("import_markdown_folder", { input });
}

export function importNotionZip(input: ImportInput): Promise<ImportResult> {
  return safeInvoke<ImportResult>("import_notion_zip", { input });
}

// ============================================================================
// Multi-View Databases [Unlocked]
// ============================================================================

export function listDatabases(workspaceId: string): Promise<DatabaseMeta[]> {
  return safeInvoke<DatabaseMeta[]>("list_databases", { workspaceId });
}

export function getDatabase(workspaceId: string, databaseId: string): Promise<DatabaseFullData> {
  return safeInvoke<DatabaseFullData>("get_database", { workspaceId, databaseId });
}

export function getDatabaseByPageId(
  workspaceId: string,
  pageId: string,
): Promise<DatabaseFullData | null> {
  return safeInvoke<DatabaseFullData | null>("get_database_by_page_id", { workspaceId, pageId });
}

export function getRowDatabaseContext(
  workspaceId: string,
  pageId: string,
): Promise<RowDatabaseContext | null> {
  return safeInvoke<RowDatabaseContext | null>("get_row_database_context", { workspaceId, pageId });
}

export function createDatabase(input: CreateDatabaseInput): Promise<DatabaseFullData> {
  return safeInvoke<DatabaseFullData>("create_database", { input });
}

export function updateDatabase(input: UpdateDatabaseInput): Promise<DatabaseMeta> {
  return safeInvoke<DatabaseMeta>("update_database", { input });
}

export function createDatabaseField(input: CreateDatabaseFieldInput): Promise<DatabaseFieldDef> {
  return safeInvoke<DatabaseFieldDef>("create_database_field", { input });
}

export function updateDatabaseField(input: UpdateDatabaseFieldInput): Promise<DatabaseFieldDef> {
  return safeInvoke<DatabaseFieldDef>("update_database_field", { input });
}

export function deleteDatabaseField(
  workspaceId: string,
  databaseId: string,
  fieldId: string,
): Promise<void> {
  return safeInvoke<void>("delete_database_field", { workspaceId, databaseId, fieldId });
}

export function createDatabaseView(input: CreateDatabaseViewInput): Promise<DatabaseViewDef> {
  return safeInvoke<DatabaseViewDef>("create_database_view", { input });
}

export function updateDatabaseView(input: UpdateDatabaseViewInput): Promise<DatabaseViewDef> {
  return safeInvoke<DatabaseViewDef>("update_database_view", { input });
}

export function deleteDatabaseView(
  workspaceId: string,
  databaseId: string,
  viewId: string,
): Promise<void> {
  return safeInvoke<void>("delete_database_view", { workspaceId, databaseId, viewId });
}

export function createDatabaseRow(input: CreateDatabaseRowInput): Promise<DatabaseRowItem> {
  return safeInvoke<DatabaseRowItem>("create_database_row", { input });
}

export function updateDatabaseRow(input: UpdateDatabaseRowInput): Promise<DatabaseRowItem> {
  return safeInvoke<DatabaseRowItem>("update_database_row", { input });
}

export function deleteDatabaseRow(
  workspaceId: string,
  databaseId: string,
  rowId: string,
): Promise<void> {
  return safeInvoke<void>("delete_database_row", { workspaceId, databaseId, rowId });
}

// ============================================================================
// Local MCP Server [Unlocked]
// ============================================================================

export function getMcpStatus(): Promise<McpServerStatus> {
  return safeInvoke<McpServerStatus>("get_mcp_status", {});
}

export function updateMcpConfig(input: UpdateMcpConfigInput): Promise<McpServerStatus> {
  return safeInvoke<McpServerStatus>("update_mcp_config", { input });
}

export function regenerateMcpToken(): Promise<McpServerStatus> {
  return safeInvoke<McpServerStatus>("regenerate_mcp_token", {});
}

// ============================================================================
// Backend Event Subscriptions
// ============================================================================

async function safeListen<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime() && !(remoteAddress() &&
    (event === "security:lock_changed" || event === "ui:open_quick_capture"))) {
    return () => {};
  }
  return listen<T>(event, (ev) => handler(ev.payload));
}

export function onSecurityLockChanged(
  handler: (payload: SecurityLockChangedEvent) => void,
): Promise<UnlistenFn> {
  return safeListen<SecurityLockChangedEvent>("security:lock_changed", handler);
}

export function onPageBlocksSynced(
  handler: (payload: PageBlocksSyncedEvent) => void,
): Promise<UnlistenFn> {
  return safeListen<PageBlocksSyncedEvent>("page:blocks_synced", handler);
}

export function onPageTreeChanged(
  handler: (payload: PageTreeChangedEvent) => void,
): Promise<UnlistenFn> {
  return safeListen<PageTreeChangedEvent>("page:tree_changed", handler);
}

export function onSyncProgress(
  handler: (payload: SyncProgressEvent) => void,
): Promise<UnlistenFn> {
  return safeListen<SyncProgressEvent>("sync:progress", handler);
}

export function onWorkspaceSwitched(
  handler: (payload: WorkspaceSwitchedEvent) => void,
): Promise<UnlistenFn> {
  return safeListen<WorkspaceSwitchedEvent>("workspace:switched", handler);
}

export function onOpenQuickCapture(handler: () => void): Promise<UnlistenFn> {
  return safeListen<Record<string, never>>("ui:open_quick_capture", () => handler());
}
