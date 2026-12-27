export type LockMode = "quick" | "deep";
export type LockState = "unlocked" | "quick_locked" | "deep_locked";
export type PinFormat = "digits4" | "digits6" | "alphanumeric";
export type KeyMode = "shared_master" | "independent_password";
export type NodeType = "document" | "folder" | "database";
export type LinkType = "page_link" | "block_ref" | "synced_block";
export type SearchScope = "all" | "title_only" | "content_only" | "attachment_only";
export type QuickCaptureTarget = "inbox" | "daily_note";
export type SyncProviderKind = "none" | "web_dav" | "s3";
export type SyncStateKind = "idle" | "pushing" | "pulling" | "conflict_detected" | "error";
export type ThemeMode = "light" | "warm" | "dark" | "klein" | "system";

export type AppError =
  | { code: "NotInitialized" }
  | { code: "ClientLocked"; detail: { mode: LockMode } }
  | { code: "WorkspaceLocked"; detail: { workspace_id: string } }
  | { code: "InvalidCredentials"; detail: { remaining_attempts: number } }
  | { code: "LockoutCooldown"; detail: { retry_after_sec: number } }
  | { code: "PinDisabledRequireMaster" }
  | { code: "CryptoIntegrityFailed"; detail: string }
  | { code: "NotFound"; detail: string }
  | { code: "BlockConflict" }
  | { code: "SyncTransportError"; detail: string }
  | { code: "IoError"; detail: string }
  | { code: "InvalidInput"; detail: string }
  | { code: "StorageError"; detail: string };

export interface SecurityPolicy {
  pin_enabled: boolean;
  pin_format: PinFormat;
  auto_lock_idle_secs: number;
  deep_lock_grace_secs: number;
  lock_on_startup: boolean;
  lock_on_minimize: boolean;
  lock_on_system_sleep: boolean;
  immediate_deep_lock: boolean;
  clear_clipboard_on_lock: boolean;
  exclude_from_capture: boolean;
  blind_quick_capture_when_locked: boolean;
  biometric_enabled: boolean;
  keychain_enabled: boolean;
  mobile_background_grace_secs: number;
  android_flag_secure: boolean;
}

export interface SecurityStatus {
  initialized: boolean;
  lock_state: LockState;
  pin_enabled: boolean;
  pin_format: PinFormat;
  biometric_available: boolean;
  lockout_until: number | null;
  failed_pin_attempts: number;
  pin_disabled_require_master: boolean;
  active_workspace_id: string | null;
  policy: SecurityPolicy;
}

export interface InitMasterSecurityInput {
  master_password: string;
  pin_code?: string | null;
  pin_format?: PinFormat | null;
  enable_biometric: boolean;
  enable_keychain: boolean;
  initial_workspace_name?: string | null;
}

export interface InitMasterSecurityResult {
  recovery_words: string[];
  default_workspace_id: string;
  status: SecurityStatus;
}

export interface UnlockRecoveryInput {
  mnemonic_words: string[];
  new_master_password: string;
  new_pin?: string | null;
  new_pin_format?: PinFormat | null;
}

export interface UpdateSecurityPolicyInput {
  new_pin?: string | null;
  clear_pin?: boolean | null;
  current_master_password?: string | null;
  policy: SecurityPolicy;
}

export interface RotateMasterPasswordInput {
  current_master_password: string;
  new_master_password: string;
}

export interface RotateMasterPasswordResult {
  workspaces_rotated: number;
  elapsed_ms: number;
}

export interface WorkspaceSummary {
  id: string;
  name: string;
  icon: string;
  accent_color: string;
  local_path: string;
  key_mode: KeyMode;
  is_locked: boolean;
  is_encrypted: boolean;
  sync_provider: SyncProviderKind;
  sync_state: SyncStateKind;
  disk_usage_bytes: number;
  created_at: number;
  updated_at: number;
}

export interface CreateWorkspaceInput {
  name: string;
  icon?: string | null;
  accent_color?: string | null;
  custom_path?: string | null;
  independent_password?: string | null;
}

export interface UpdateWorkspaceInput {
  workspace_id: string;
  name?: string | null;
  icon?: string | null;
  accent_color?: string | null;
}

export interface MovePageCrossWorkspaceInput {
  source_workspace_id: string;
  target_workspace_id: string;
  page_id: string;
  target_parent_id?: string | null;
  copy_only: boolean;
}

export interface PageProps {
  full_width: boolean;
  font_family: string;
  small_text: boolean;
  read_only_lock: boolean;
  show_toc: boolean;
}

export interface PageNode {
  id: string;
  parent_id: string | null;
  order_key: string;
  node_type: NodeType;
  title: string;
  icon: string | null;
  is_favorite: boolean;
  is_template: boolean;
  is_node_locked: boolean;
  is_deleted: boolean;
  deleted_at: number | null;
  updated_at: number;
}

export interface PageMeta extends PageNode {
  cover_json: string | null;
  page_props: PageProps;
  node_lock_meta_json: string | null;
  created_at: number;
  hlc: string;
}

export interface CreatePageInput {
  workspace_id: string;
  parent_id?: string | null;
  after_page_id?: string | null;
  node_type: NodeType;
  title: string;
  icon?: string | null;
  template_id?: string | null;
  is_template?: boolean | null;
}

export interface MovePageInput {
  workspace_id: string;
  page_id: string;
  new_parent_id?: string | null;
  prev_order_key?: string | null;
  next_order_key?: string | null;
}

export interface UpdatePageMetaInput {
  workspace_id: string;
  page_id: string;
  title?: string | null;
  icon?: string | null;
  cover_json?: string | null;
  page_props?: PageProps | null;
  is_favorite?: boolean | null;
  is_template?: boolean | null;
  is_node_locked?: boolean | null;
  node_lock_meta_json?: string | null;
}

export type BlockType =
  | "paragraph"
  | "heading"
  | "bullet_list_item"
  | "ordered_list_item"
  | "todo_item"
  | "toggle"
  | "quote"
  | "callout"
  | "divider"
  | "code_block"
  | "math_block"
  | "mermaid_block"
  | "table"
  | "column_list"
  | "column"
  | "image"
  | "audio"
  | "video"
  | "pdf"
  | "file"
  | "bookmark"
  | "toc"
  | "synced_block"
  | "subpage_ref"
  /** Reserved future extension slot for relational databases (V3+). Do not implement UI yet. */
  | "database_ref";

export interface BlockRecord {
  id: string;
  page_id: string;
  parent_id: string | null;
  order_key: string;
  block_type: BlockType | string;
  props_json: string;
  content_json: string;
  plain_text: string;
  is_deleted: boolean;
  created_at: number;
  updated_at: number;
  hlc: string;
}

export interface PageBlocksResponse {
  page: PageMeta;
  blocks: BlockRecord[];
  hlc: string;
}

export type BlockMutation =
  | {
      kind: "upsert_block";
      id: string;
      parent_id: string | null;
      order_key: string;
      block_type: string;
      props_json: string;
      content_json: string;
      plain_text: string;
    }
  | {
      kind: "move_block";
      id: string;
      new_parent_id: string | null;
      new_order_key: string;
    }
  | {
      kind: "delete_block";
      id: string;
    };

export interface ApplyBlockMutationsInput {
  workspace_id: string;
  page_id: string;
  mutations: BlockMutation[];
}

export interface ApplyBlockMutationsResult {
  page_id: string;
  latest_hlc: string;
  applied_count: number;
  updated_block_ids: string[];
  block_hlcs: Record<string, string>;
}

export interface AttachmentMeta {
  id: string;
  page_id: string;
  block_id: string | null;
  blob_id: string;
  thumb_blob_id: string | null;
  original_name: string;
  mime_type: string;
  size_bytes: number;
  sha256_plain: string;
  meta_json: string;
  blob_uri: string;
  thumb_uri: string | null;
  created_at: number;
}

export interface FolderItemsResponse {
  folder_id: string;
  subpages: PageNode[];
  attachments: AttachmentMeta[];
}

export interface BacklinkItem {
  source_page_id: string;
  source_page_title: string;
  source_page_icon: string | null;
  source_block_id: string;
  target_page_id: string;
  target_block_id: string | null;
  link_type: LinkType;
  snippet: string;
  updated_at: number;
}

export interface BlockPreview {
  block_id: string;
  page_id: string;
  page_title: string;
  page_icon: string | null;
  block_type: string;
  plain_text: string;
  content_json: string;
  props_json: string;
}

export interface PageSnapshotMeta {
  id: string;
  page_id: string;
  snapshot_reason: string;
  block_count: number;
  created_at: number;
}

export interface HighlightSpan {
  start: number;
  end: number;
}

export interface SearchQuery {
  query: string;
  updated_since?: number | null;
  workspace_ids?: string[] | null;
  scope: SearchScope;
  tag_ids?: string[] | null;
  limit?: number | null;
}

export interface SearchHit {
  workspace_id: string;
  page_id: string;
  block_id: string | null;
  entity_type: string;
  title: string;
  snippet: string;
  highlights: HighlightSpan[];
  score: number;
  updated_at: number;
}

export interface SyncConfigInput {
  workspace_id: string;
  provider: SyncProviderKind;
  endpoint: string;
  bucket?: string | null;
  region?: string | null;
  prefix?: string | null;
  username?: string | null;
  access_key_id?: string | null;
  password_or_secret?: string | null;
  auto_sync_interval_secs: number;
  wifi_only_attachments: boolean;
  lazy_attachments: boolean;
}

export interface SyncConflictInfo {
  page_id: string;
  block_id: string;
  conflict_block_id: string;
  source_device_id: string;
  detected_at: number;
  summary: string;
}

export interface SyncStatus {
  workspace_id: string;
  provider: SyncProviderKind;
  state: SyncStateKind;
  pending_ops_count: number;
  last_synced_at: number | null;
  last_error: string | null;
  conflicts: SyncConflictInfo[];
}

export interface SyncReport {
  workspace_id: string;
  pushed_ops: number;
  pulled_ops: number;
  uploaded_blobs: number;
  downloaded_blobs: number;
  conflicts: SyncConflictInfo[];
  completed_at: number;
}

export type PageExportFormat = "markdown" | "docx" | "pdf";

export interface ExportPageInput {
  workspace_id: string;
  page_id: string;
  format: PageExportFormat;
  output_file_path: string;
}

export interface ExportResult {
  output_path: string;
  pages_exported: number;
  attachments_exported: number;
  bytes_written: number;
}

export interface ImportResult {
  pages_imported: number;
  blocks_imported: number;
  attachments_imported: number;
  warnings: string[];
}

/** Simple enhanced table JSON model stored inside `table` block's `content_json` / `props_json` */
export interface EnhancedTableCell {
  align?: "left" | "center" | "right";
  bgColor?: string | null;
  content: unknown[];
}

export interface EnhancedTableData {
  hasHeaderRow: boolean;
  hasHeaderCol: boolean;
  colWidths: number[];
  rows: EnhancedTableCell[][];
}

export type BlockColorKey =
  | "default"
  | "gray"
  | "brown"
  | "orange"
  | "yellow"
  | "green"
  | "blue"
  | "purple"
  | "pink"
  | "red"
  | "teal";

export interface TocHeadingItem {
  blockId: string;
  level: 1 | 2 | 3;
  text: string;
}

export interface EditorUploadResult {
  attachmentId: string;
  blobUri: string;
  originalName: string;
  mimeType: string;
  sizeBytes?: number;
}

// ============================================================================
// Multi-View Database Types
// ============================================================================

export type DatabaseFieldType =
  | "title"
  | "text"
  | "number"
  | "select"
  | "multi_select"
  | "checkbox"
  | "date"
  | "url"
  | "email"
  | "phone"
  | "created_time"
  | "updated_time"
  | "auto_id"
  | "relation"
  | "rollup"
  | "formula";

export type DatabaseViewType = "table" | "board" | "calendar" | "gallery" | "list" | "timeline";

export interface DatabaseMeta {
  id: string;
  page_id: string | null;
  title: string;
  icon: string | null;
  description: string;
  is_inline: boolean;
  auto_id_prefix: string;
  next_auto_id: number;
  created_at: number;
  updated_at: number;
  hlc: string;
}

export interface DatabaseFieldDef {
  id: string;
  database_id: string;
  name: string;
  field_type: DatabaseFieldType;
  order_key: string;
  options_json: string;
  width: number;
  is_visible: boolean;
  is_primary: boolean;
}

export interface DatabaseViewDef {
  id: string;
  database_id: string;
  name: string;
  view_type: DatabaseViewType;
  order_key: string;
  config_json: string;
}

export interface DatabaseRowItem {
  auto_id_suffix?: string | null;
  cell_conflicts_json?: string | null;
  id: string;
  database_id: string;
  page_id: string;
  order_key: string;
  auto_id: number;
  title: string;
  icon: string | null;
  cover_json: string | null;
  values_json: string;
  created_at: number;
  updated_at: number;
  hlc: string;
}

export interface DatabaseFullData {
  database: DatabaseMeta;
  fields: DatabaseFieldDef[];
  views: DatabaseViewDef[];
  rows: DatabaseRowItem[];
}

export interface RowDatabaseContext {
  database: DatabaseMeta;
  fields: DatabaseFieldDef[];
  row: DatabaseRowItem;
}

export interface CreateDatabaseInput {
  workspace_id: string;
  parent_id?: string | null;
  page_id?: string | null;
  title: string;
  icon?: string | null;
  description?: string | null;
  is_inline: boolean;
  auto_id_prefix?: string | null;
}

export interface UpdateDatabaseInput {
  expected_title?: string;
  expected_description?: string;
  workspace_id: string;
  database_id: string;
  title?: string | null;
  icon?: string | null;
  description?: string | null;
  auto_id_prefix?: string | null;
}

export interface CreateDatabaseFieldInput {
  workspace_id: string;
  database_id: string;
  name: string;
  field_type: DatabaseFieldType;
  options_json?: string | null;
  width?: number | null;
}

export interface UpdateDatabaseFieldInput {
  workspace_id: string;
  database_id: string;
  field_id: string;
  name?: string | null;
  field_type?: DatabaseFieldType | null;
  order_key?: string | null;
  options_json?: string | null;
  width?: number | null;
  is_visible?: boolean | null;
}

export interface CreateDatabaseViewInput {
  workspace_id: string;
  database_id: string;
  name: string;
  view_type: DatabaseViewType;
  config_json?: string | null;
}

export interface UpdateDatabaseViewInput {
  workspace_id: string;
  database_id: string;
  view_id: string;
  name?: string | null;
  view_type?: DatabaseViewType | null;
  order_key?: string | null;
  config_json?: string | null;
}

export interface CreateDatabaseRowInput {
  workspace_id: string;
  database_id: string;
  title?: string | null;
  icon?: string | null;
  values_json?: string | null;
}

export interface UpdateDatabaseRowInput {
  expected_title?: string;
  workspace_id: string;
  database_id: string;
  row_id: string;
  title?: string | null;
  icon?: string | null;
  order_key?: string | null;
  values_json?: string | null;
  changed_field_id?: string;
  expected_value_json?: string;
  resolve_cell_hlcs?: string[];
}

// ============================================================================
// Local MCP Server Types
// ============================================================================

export interface McpServerConfig {
  enabled: boolean;
  port: number;
  auth_token: string;
  read_only: boolean;
  allowed_workspace_ids: string[];
}

export interface McpServerStatus {
  running: boolean;
  endpoint_url: string;
  config: McpServerConfig;
  last_error: string | null;
}

export interface UpdateMcpConfigInput {
  enabled: boolean;
  port: number;
  read_only: boolean;
  allowed_workspace_ids: string[];
}

export interface BackgroundRunConfig {
  close_to_tray: boolean;
  background_auto_sync: boolean;
  launch_at_startup: boolean;
}
