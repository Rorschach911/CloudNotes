import { SwitchConnection } from "@/features/connection/ConnectionGate";
import { NativeAuthenticator } from "@/features/lock/NativeAuthenticator";
import { passwordRule, validPassword, validPin } from "@/lib/password";
import type {
  BackgroundRunConfig,
  BlockMutation,
  BlockRecord,
  ExportResult,
  ImportResult,
  RotateMasterPasswordResult,
  SecurityPolicy,
  SyncConfigInput,
  SyncProviderKind,
} from "@cloudnotes/shared-types";
import {
  Badge,
  Button,
  Input,
  Modal,
  Tabs,
  ThemeSwitcher,
  useToast,
} from "@cloudnotes/ui";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Cloud,
  Download,
  FolderOpen,
  HardDrive,
  KeyRound,
  Palette,
  Plug,
  RefreshCw,
  Shield,
  Upload,
  UserRound,
  Zap,
} from "lucide-react";
import React, { useEffect, useState } from "react";
import { CloudNotesLogo } from "@/CloudNotesLogo";
import { flushAllEditors } from "@/lib/editorRegistry";
import { formatBytes, formatDateTime, WORKSPACE_ACCENT_PRESETS } from "@/lib/format";
import {
  configureSync,
  exportMarkdown,
  exportVaultBackup,
  formatAppError,
  getBackgroundConfig,
  getPageBlocks,
  importMarkdownFolder,
  importNotionZip,
  isTauriRuntime,
  joinCloudWorkspace,
  testSyncConnection,
  updateBackgroundConfig,
} from "@/lib/ipc";
import { useSecurityStore } from "@/stores/securityStore";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore, type SettingsTab } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";
import { WebLogoutButton } from "../lock/WebSession";
import { AccountPanel } from "../account/AccountPanel";
import { ServerBackups } from "../account/Backups";
import { McpSettingsPanel } from "./McpSettingsPanel";
import { DesktopUpdates } from "./DesktopUpdates";
import { RestoreVaultPanel } from "./RestoreVaultPanel";
import { TransferPanel } from "./TransferPanel";
import { PrivateSpacePanel } from "./PrivateSpacePanel";

import { DataCenter } from "./DataCenter";
import { BlockConflictDialog } from "../document/BlockConflictDialog";
import { conflictSource } from "../document/blockComparison";

export function SettingsModal() {
  const { pushToast } = useToast();

  const isTauri = isTauriRuntime();
  const open = useUiStore((s) => s.settingsOpen);
  const setOpen = useUiStore((s) => s.setSettingsOpen);
  const tab = useUiStore((s) => s.settingsTab);
  const setTab = useUiStore((s) => s.setSettingsTab);
  const theme = useUiStore((s) => s.theme);
  const setTheme = useUiStore((s) => s.setTheme);

  const securityStatus = useSecurityStore((s) => s.status);
  const updatePolicy = useSecurityStore((s) => s.updatePolicy);
  const rotateMasterPassword = useSecurityStore((s) => s.rotateMasterPassword);

  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const pageTree = useWorkspaceStore((s) => s.pageTree);
  const syncStatus = useWorkspaceStore((s) => s.syncStatus);
  const syncing = useWorkspaceStore((s) => s.syncing);
  const loadSyncStatus = useWorkspaceStore((s) => s.loadSyncStatus);
  const triggerSync = useWorkspaceStore((s) => s.triggerSync);
  const loadPageTree = useWorkspaceStore((s) => s.loadPageTree);
  const updateWorkspace = useWorkspaceStore((s) => s.updateWorkspace);

  const openPage = useTabsStore((s) => s.openPage);
  const [review, setReview] = useState<{ ws: string; warning: BlockRecord; edit: BlockMutation } | null>(null);
  useEffect(() => { setReview(null); }, [activeWorkspaceId, open]);
  const compareConflict = async (page: string, originalId: string, warningId: string) => {
    const ws = activeWorkspaceId;
    if (!ws) return;
    try {
      await flushAllEditors(true);
      const { blocks } = await getPageBlocks(ws, page);
      const warning = blocks.find(b => b.id === warningId);
      if (!warning) { await loadSyncStatus(ws); return; }
      if (useWorkspaceStore.getState().activeWorkspaceId === ws && useUiStore.getState().settingsOpen) {
        setReview({ ws, warning, edit: conflictSource(warning, originalId) });
      }
    } catch (err) {
      pushToast({ title: "暂时无法比较", description: formatAppError(err), variant: "error" });
    }
  };

  // -------- Security Tab State --------
  const [policyDraft, setPolicyDraft] = useState<SecurityPolicy | null>(null);
  const [newPin, setNewPin] = useState("");
  const [clearPin, setClearPin] = useState(false);
  const [policyMasterPwd, setPolicyMasterPwd] = useState("");
  const [savingPolicy, setSavingPolicy] = useState(false);

  const [rotCurrentPwd, setRotCurrentPwd] = useState("");
  const [rotNewPwd, setRotNewPwd] = useState("");
  const [rotConfirmPwd, setRotConfirmPwd] = useState("");
  const [rotating, setRotating] = useState(false);
  const [rotateResult, setRotateResult] = useState<RotateMasterPasswordResult | null>(null);

  // -------- Sync Tab State --------
  const [provider, setProvider] = useState<SyncProviderKind>("none");
  const [endpoint, setEndpoint] = useState("");
  const [bucket, setBucket] = useState("");
  const [region, setRegion] = useState("us-east-1");
  const [prefix, setPrefix] = useState("cloudnotes/");
  const [username, setUsername] = useState("");
  const [secret, setSecret] = useState("");
  const [autoInterval, setAutoInterval] = useState(60);
  const [wifiOnly, setWifiOnly] = useState(true);
  const [lazyAttachments, setLazyAttachments] = useState(true);
  const [testingConn, setTestingConn] = useState(false);
  const [savingSync, setSavingSync] = useState(false);
  const [joinMode, setJoinMode] = useState(false);
  const [joinId, setJoinId] = useState("");
  const [vaultPassword, setVaultPassword] = useState("");
  const [joining, setJoining] = useState(false);

  // -------- Import/Export Tab State --------
  const [exportMdDir, setExportMdDir] = useState("");
  const [useWikilinks, setUseWikilinks] = useState(true);
  const [exportVaultFile, setExportVaultFile] = useState("");
  const [importMdDir, setImportMdDir] = useState("");
  const [importNotionFile, setImportNotionFile] = useState("");
  const [portBusy, setPortBusy] = useState<string | null>(null);
  const [lastExportResult, setLastExportResult] = useState<ExportResult | null>(null);
  const [lastImportResult, setLastImportResult] = useState<ImportResult | null>(null);

  // -------- Appearance / Workspace Edit State --------
  const [editingWsId, setEditingWsId] = useState<string | null>(null);
  const [editingWsName, setEditingWsName] = useState("");
  const [editingWsColor, setEditingWsColor] = useState(WORKSPACE_ACCENT_PRESETS[0]);
  const [bgConfig, setBgConfig] = useState<BackgroundRunConfig>({
    close_to_tray: true,
    background_auto_sync: true,
    launch_at_startup: false,
  });
  const [savingBg, setSavingBg] = useState(false);

  useEffect(() => {
    if (open && isTauri) {
      void getBackgroundConfig()
        .then((cfg) => setBgConfig(cfg))
        .catch(() => {});
    }
  }, [open, isTauri]);

  const handleUpdateBgConfig = async (patch: Partial<BackgroundRunConfig>) => {
    const next: BackgroundRunConfig = { ...bgConfig, ...patch };
    setBgConfig(next);
    setSavingBg(true);
    try {
      const saved = await updateBackgroundConfig(next);
      setBgConfig(saved);
      pushToast({ title: "后台运行设置已生效", variant: "success" });
    } catch (err) {
      pushToast({
        title: "更新后台运行设置失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setSavingBg(false);
    }
  };

  useEffect(() => {
    if (open && securityStatus) {
      setPolicyDraft(isTauri ? { ...securityStatus.policy } : {
        ...securityStatus.policy,
        pin_format: "digits6",
        biometric_enabled: false,
        keychain_enabled: false,
        blind_quick_capture_when_locked: false,
        immediate_deep_lock: false,
      });
      setNewPin("");
      setClearPin(false);
      setPolicyMasterPwd("");
    }
  }, [open, securityStatus, isTauri]);

  const selectSyncMode = (join: boolean) => {
    setJoinMode(join);
    setProvider(join ? "web_dav" : syncStatus?.provider ?? "none");
    setJoinId("");
    setVaultPassword("");
    setSecret("");
    setUsername("");
    setEndpoint("");
    setBucket("");
    setRegion("us-east-1");
    setPrefix("cloudnotes/");
  };

  useEffect(() => {
    if (!open || tab !== "sync" || !isTauri) {
      setJoinMode(false);
      setVaultPassword("");
      setSecret("");
      setJoinId("");
      setEndpoint("");
      setUsername("");
      setBucket("");
      setRegion("us-east-1");
      setPrefix("cloudnotes/");
    }
  }, [open, tab, isTauri]);

  useEffect(() => {
    if (open && !joinMode && syncStatus?.workspace_id === activeWorkspaceId) {
      setProvider(syncStatus.provider);
    }
  }, [open, activeWorkspaceId, joinMode, syncStatus?.provider, syncStatus?.workspace_id]);

  const handleSavePolicy = async () => {
    if (!policyDraft) return;
    if (!clearPin && newPin && !validPin(newPin)) {
      pushToast({ title: "PIN 必须为 6 位数字。", variant: "warning" });
      return;
    }
    setSavingPolicy(true);
    try {
      await updatePolicy({
        new_pin: !clearPin && newPin ? newPin : null,
        clear_pin: clearPin ? true : null,
        current_master_password: policyMasterPwd.trim() ? policyMasterPwd : null,
        policy: {
          ...policyDraft,
          pin_format: newPin && !clearPin ? "digits6" : policyDraft.pin_format,
          pin_enabled: clearPin
            ? false
            : newPin
              ? true
              : policyDraft.pin_enabled,
        },
      });
      setNewPin("");
      setClearPin(false);
      setPolicyMasterPwd("");
      pushToast({ title: "安全策略已更新", variant: "success" });
    } catch (err) {
      pushToast({ title: "保存安全策略失败", description: formatAppError(err), variant: "error" });
    } finally {
      setSavingPolicy(false);
    }
  };

  const handleRotatePassword = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!rotCurrentPwd || !validPassword(rotNewPwd)) {
      pushToast({ title: !rotCurrentPwd ? "请输入当前主密码" : passwordRule, variant: "warning" });
      return;
    }
    if (rotNewPwd !== rotConfirmPwd) {
      pushToast({ title: "两次输入的新主密码不一致", variant: "warning" });
      return;
    }
    setRotating(true);
    setRotateResult(null);
    try {
      const res = await rotateMasterPassword({
        current_master_password: rotCurrentPwd,
        new_master_password: rotNewPwd,
      });
      setRotateResult(res);
      setRotCurrentPwd("");
      setRotNewPwd("");
      setRotConfirmPwd("");
      pushToast({
        title: `主密码极速轮换成功 (${res.elapsed_ms} ms)`,
        description: `已重新封装 ${res.workspaces_rotated} 个工作空间数据密钥，无需重写密文库。`,
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "主密码轮换失败", description: formatAppError(err), variant: "error" });
    } finally {
      setRotating(false);
    }
  };

  const buildSyncInput = (): SyncConfigInput => ({
    workspace_id: activeWorkspaceId ?? "",
    provider,
    endpoint: endpoint.trim(),
    bucket: provider === "s3" ? bucket.trim() || null : null,
    region: provider === "s3" ? region.trim() || null : null,
    prefix: prefix.trim() || null,
    username: provider === "web_dav" ? username.trim() || null : null,
    access_key_id: provider === "s3" ? username.trim() || null : null,
    password_or_secret: secret || null,
    auto_sync_interval_secs: autoInterval,
    wifi_only_attachments: wifiOnly,
    lazy_attachments: lazyAttachments,
  });

  const handleTestSync = async () => {
    if (!activeWorkspaceId) return;
    setTestingConn(true);
    try {
      const msg = await testSyncConnection(buildSyncInput());
      pushToast({ title: "连接测试成功", description: msg, variant: "success" });
    } catch (err) {
      pushToast({ title: "连接测试失败", description: formatAppError(err), variant: "error" });
    } finally {
      setTestingConn(false);
    }
  };

  const handleSaveSync = async () => {
    if (!activeWorkspaceId || joinMode) return;
    setSavingSync(true);
    try {
      await configureSync(buildSyncInput());
      await loadSyncStatus(activeWorkspaceId);
      pushToast({ title: "云同步配置已加密保存", variant: "success" });
    } catch (err) {
      pushToast({ title: "保存同步配置失败", description: formatAppError(err), variant: "error" });
    } finally {
      setSavingSync(false);
    }
  };

  const handleJoinCloud = async () => {
    if (!joinMode || joining || !isTauri || !vaultPassword || !joinId.trim()) return;
    const input = { ...buildSyncInput(), workspace_id: joinId.trim().toUpperCase() };
    setJoining(true);
    setVaultPassword("");
    try {
      const result = await joinCloudWorkspace(input, vaultPassword);
      selectSyncMode(false);
      if (!isTauriRuntime()) return;
      try {
        await useWorkspaceStore.getState().loadWorkspaces();
      } catch {
        pushToast({ title: "已加入云端工作空间，请重新解锁后查看", variant: "warning" });
        return;
      }
      pushToast({
        title: "已加入云端工作空间",
        description: `已拉取 ${result.pulled_ops} 条数据。请从工作空间列表打开，独立空间仍需输入原独立密码。`,
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "无法加入云端工作空间", description: formatAppError(err), variant: "error" });
    } finally {
      setJoining(false);
    }
  };

  const handleSyncNow = async () => {
    if (!activeWorkspaceId) return;
    try {
      const report = await triggerSync(activeWorkspaceId);
      pushToast({
        title: "同步完成",
        description: `推送 ${report.pushed_ops} 条，拉取 ${report.pulled_ops} 条，上传附件 ${report.uploaded_blobs} 个`,
        variant: report.conflicts.length > 0 ? "warning" : "success",
      });
    } catch (err) {
      pushToast({ title: "同步执行失败", description: formatAppError(err), variant: "error" });
    }
  };

  const pickDirectory = async (setter: (p: string) => void) => {
    if (!isTauriRuntime()) {
      pushToast({ title: "非原生环境请手动输入路径", variant: "info" });
      return;
    }
    try {
      const selected = await openDialog({ directory: true, multiple: false });
      if (typeof selected === "string") setter(selected);
    } catch {
      pushToast({ title: "打开目录选择器失败，可手动输入路径", variant: "warning" });
    }
  };

  const pickFile = async (setter: (p: string) => void, extensions: string[]) => {
    if (!isTauriRuntime()) {
      pushToast({ title: "非原生环境请手动输入路径", variant: "info" });
      return;
    }
    try {
      const selected = await openDialog({
        directory: false,
        multiple: false,
        filters: [{ name: "File", extensions }],
      });
      if (typeof selected === "string") setter(selected);
    } catch {
      pushToast({ title: "打开文件选择器失败，可手动输入路径", variant: "warning" });
    }
  };

  const pickSaveVault = async () => {
    if (!isTauriRuntime()) {
      pushToast({ title: "非原生环境请手动输入输出文件路径", variant: "info" });
      return;
    }
    try {
      const selected = await saveDialog({
        defaultPath: "cloudnotes-backup.cnote-vault",
        filters: [{ name: "CloudNotes Encrypted Vault", extensions: ["cnote-vault"] }],
      });
      if (typeof selected === "string") setExportVaultFile(selected);
    } catch {
      pushToast({ title: "打开保存对话框失败，可手动输入路径", variant: "warning" });
    }
  };

  const runExportMarkdown = async () => {
    if (!activeWorkspaceId || (isTauri && !exportMdDir.trim())) return;
    setPortBusy("export_md");
    try {
      const res = await exportMarkdown({
        workspace_id: activeWorkspaceId,
        root_page_id: null,
        output_dir: exportMdDir.trim(),
        use_wikilinks: useWikilinks,
      });
      setLastExportResult(res);
      pushToast({
        title: `Markdown 导出完成（${res.pages_exported} 篇）`,
        description: res.output_path,
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "Markdown 导出失败", description: formatAppError(err), variant: "error" });
    } finally {
      setPortBusy(null);
    }
  };

  const runExportVault = async () => {
    if (!activeWorkspaceId || (isTauri && !exportVaultFile.trim())) return;
    setPortBusy("export_vault");
    try {
      await flushAllEditors(true);
      const res = await exportVaultBackup({
        workspace_id: activeWorkspaceId,
        output_file_path: exportVaultFile.trim(),
      });
      setLastExportResult(res);
      pushToast({
        title: `加密归档备份完成 (${formatBytes(res.bytes_written)})`,
        description: res.output_path,
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "加密备份失败", description: formatAppError(err), variant: "error" });
    } finally {
      setPortBusy(null);
    }
  };

  const runImportMarkdown = async () => {
    if (!activeWorkspaceId || !importMdDir.trim()) return;
    setPortBusy("import_md");
    try {
      const res = await importMarkdownFolder({
        workspace_id: activeWorkspaceId,
        target_parent_id: null,
        source_path: importMdDir.trim(),
      });
      setLastImportResult(res);
      await loadPageTree(activeWorkspaceId);
      pushToast({
        title: `导入 Markdown 完成（${res.pages_imported} 篇）`,
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "导入 Markdown 失败", description: formatAppError(err), variant: "error" });
    } finally {
      setPortBusy(null);
    }
  };

  const runImportNotion = async () => {
    if (!activeWorkspaceId || !importNotionFile.trim()) return;
    setPortBusy("import_notion");
    try {
      const res = await importNotionZip({
        workspace_id: activeWorkspaceId,
        target_parent_id: null,
        source_path: importNotionFile.trim(),
      });
      setLastImportResult(res);
      await loadPageTree(activeWorkspaceId);
      pushToast({
        title: `导入 Notion ZIP 完成（${res.pages_imported} 篇）`,
        variant: "success",
      });
    } catch (err) {
      pushToast({ title: "导入 Notion ZIP 失败", description: formatAppError(err), variant: "error" });
    } finally {
      setPortBusy(null);
    }
  };

  const handleSaveWorkspaceEdit = async (wsId: string) => {
    try {
      await updateWorkspace({
        workspace_id: wsId,
        name: editingWsName.trim() || undefined,
        accent_color: editingWsColor,
      });
      setEditingWsId(null);
      pushToast({ title: "工作空间信息已更新", variant: "success" });
    } catch (err) {
      pushToast({ title: "更新失败", description: formatAppError(err), variant: "error" });
    }
  };

  return (
    <Modal
      open={open}
      onClose={() => setOpen(false)}
      size="xl"
      title={
        <span className="flex items-center gap-2">
          <CloudNotesLogo size={28} />
          CloudNotes 设置与安全中心
        </span>
      }
    >
      <div className="space-y-4">
        {review && activeWorkspaceId === review.ws && <BlockConflictDialog
          workspaceId={review.ws} pageId={review.warning.page_id} warning={review.warning}
          mutations={[review.edit]} expectedHlcs={{ [review.edit.id]: "conflict-copy" }}
          onClose={() => setReview(null)}
          onResolved={() => { setReview(null); void loadSyncStatus(review.ws); }}
        />}
        <SwitchConnection />
        <Tabs
          activeKey={tab}
          className="flex-wrap"
          onChange={(k) => setTab(k as SettingsTab)}
          items={[
            { key: "security", label: "安全策略", icon: <Shield size={14} /> },
            ...(!isTauri ? [{ key: "account", label: "账号管理", icon: <UserRound size={14} /> }] : []),
            { key: "sync", label: "云端同步", icon: <Cloud size={14} /> },
            { key: "mcp", label: "MCP 服务", icon: <Plug size={14} /> },
            { key: "port", label: "数据管理", icon: <HardDrive size={14} /> },
            { key: "appearance", label: "外观与存储", icon: <Palette size={14} /> },
          ].filter(({ key }) => isTauri || (key !== "sync" && key !== "mcp"))}
        />

        {!isTauri && tab === "account" && <AccountPanel />}

        {/* TAB 1: SECURITY POLICY & MASTER PASSWORD ROTATION */}
        {tab === "security" && policyDraft && (
          <div className="space-y-5">
            {open && activeWorkspaceId && <PrivateSpacePanel key={activeWorkspaceId} workspaceId={activeWorkspaceId} />}
            {!isTauri ? (
              <section className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
                <div className="flex items-center justify-between">
                  <h4 className="m-0 text-sm font-semibold">浏览器会话</h4>
                  <WebLogoutButton />
                </div>
                <div className="flex flex-wrap items-center gap-3 text-xs">
                  <label htmlFor="web-idle">无操作自动锁定</label>
                  <select
                    id="web-idle"
                    value={policyDraft.auto_lock_idle_secs}
                    onChange={(event) => setPolicyDraft({
                      ...policyDraft,
                      auto_lock_idle_secs: Number(event.target.value),
                    })}
                    className="h-9 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2"
                  >
                    {[1, 3, 5, 15, 30].map((minutes) => (
                      <option key={minutes} value={minutes * 60}>{minutes} 分钟</option>
                    ))}
                  </select>
                  <label htmlFor="web-grace">快速锁定宽限期</label>
                  <select id="web-grace" value={policyDraft.deep_lock_grace_secs}
                    onChange={(event) => setPolicyDraft({
                      ...policyDraft, deep_lock_grace_secs: Number(event.target.value),
                    })}
                    className="h-9 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-2">
                    {[1, 3, 5, 15, 30].map((minutes) => (
                      <option key={minutes} value={minutes * 60}>{minutes} 分钟</option>
                    ))}
                  </select>
                </div>
                <Input label={securityStatus?.pin_enabled ? "修改 PIN（留空保持不变）" : "启用 PIN（可选）"}
                  type="password" autoComplete="new-password" inputMode="numeric" maxLength={6}
                  placeholder="输入 6 位数字" value={newPin} disabled={clearPin}
                  onChange={(event) => setNewPin(event.target.value.replace(/\D/g, ""))} />
                <p className="m-0 text-xs text-[var(--cn-text-secondary)]">
                  启用 PIN 后，在本次登录中使用主密码解锁过的保险库，可在快速锁定宽限期内用 PIN 解锁。超时或重新登录后仍需主密码。
                </p>
                <div className="flex flex-wrap items-center gap-3">
                  {securityStatus?.pin_enabled && (
                    <label className="flex items-center gap-2 text-xs text-[var(--cn-danger)]">
                      <input type="checkbox" checked={clearPin} onChange={(event) => setClearPin(event.target.checked)} />
                      清除并禁用 PIN
                    </label>
                  )}
                  <Button variant="primary" size="sm" loading={savingPolicy} onClick={() => void handleSavePolicy()}>
                    保存安全策略
                  </Button>
                </div>
              </section>
            ) : (
            <section className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div className="flex items-center justify-between">
                <h4 className="m-0 text-sm font-semibold text-[var(--cn-text-primary)]">
                  PIN 与自动锁屏策略
                </h4>
                <Badge variant={securityStatus?.pin_enabled ? "success" : "default"}>
                  {securityStatus?.pin_enabled ? "已启用 PIN" : "未启用 PIN"}
                </Badge>
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <p className="text-xs text-[var(--cn-text-secondary)]">
                  {securityStatus?.pin_enabled && securityStatus.pin_format !== "digits6"
                    ? "正在使用旧版 PIN，请在下方改为 6 位数字。"
                    : "PIN 为 6 位数字。"}
                </p>

                <div className="flex flex-col gap-1">
                  <label className="text-xs font-medium text-[var(--cn-text-secondary)]">
                    无操作自动锁屏
                  </label>
                  <select
                    value={policyDraft.auto_lock_idle_secs}
                    onChange={(e) =>
                      setPolicyDraft({
                        ...policyDraft,
                        auto_lock_idle_secs: Number(e.target.value),
                      })
                    }
                    className="h-9 rounded-md border border-[var(--cn-border-strong)] bg-[var(--cn-bg-surface)] px-2 text-xs text-[var(--cn-text-primary)]"
                  >
                    <option value={60}>1 分钟</option>
                    <option value={180}>3 分钟</option>
                    <option value={300}>5 分钟（推荐）</option>
                    <option value={900}>15 分钟</option>
                    <option value={1800}>30 分钟</option>
                    <option value={0}>永不自动锁定</option>
                  </select>
                </div>

                <div className="flex flex-col gap-1">
                  <label className="text-xs font-medium text-[var(--cn-text-secondary)]">
                    深度锁定宽限期（清空内存密钥）
                  </label>
                  <select
                    value={policyDraft.deep_lock_grace_secs}
                    onChange={(e) =>
                      setPolicyDraft({
                        ...policyDraft,
                        deep_lock_grace_secs: Number(e.target.value),
                      })
                    }
                    className="h-9 rounded-md border border-[var(--cn-border-strong)] bg-[var(--cn-bg-surface)] px-2 text-xs text-[var(--cn-text-primary)]"
                  >
                    <option value={0}>立即深度锁定</option>
                    <option value={300}>5 分钟</option>
                    <option value={900}>15 分钟（默认）</option>
                    <option value={3600}>1 小时</option>
                  </select>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {(
                  [
                    { key: "lock_on_startup", label: "启动时锁定" },
                    { key: "lock_on_minimize", label: "窗口最小化时锁定" },
                    { key: "lock_on_system_sleep", label: "系统休眠/锁屏时自动锁定" },
                    { key: "immediate_deep_lock", label: "手动锁屏直接进入深度锁定" },
                    { key: "clear_clipboard_on_lock", label: "锁屏时自动清空剪贴板" },
                    { key: "exclude_from_capture", label: "防截屏 / 防录屏保护" },
                    { key: "blind_quick_capture_when_locked", label: "锁屏时允许公钥盲投速记" },
                    { key: "keychain_enabled", label: "系统钥匙串 (Keychain/DPAPI) 托管" },
                    { key: "biometric_enabled", label: "启用生物识别解锁" },
                  ] as const
                ).map((item) => (
                  <label
                    key={item.key}
                    className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs text-[var(--cn-text-primary)]"
                  >
                    <span>{item.label}</span>
                    <input
                      type="checkbox"
                      checked={Boolean(policyDraft[item.key])}
                      onChange={(e) =>
                        setPolicyDraft({
                          ...policyDraft,
                          [item.key]: e.target.checked,
                        })
                      }
                      className="h-4 w-4 accent-[var(--cn-accent)]"
                    />
                  </label>
                ))}
              </div>

              <div className="grid grid-cols-1 gap-3 border-t border-[var(--cn-border)] pt-3 sm:grid-cols-2">
                <Input
                  label="设置或修改 PIN（留空则保持不变）"
                  type="password"
                  value={newPin}
                  disabled={clearPin}
                  onChange={(e) => setNewPin(e.target.value)}
                  placeholder="6 位数字"
                  inputMode="numeric"
                  maxLength={6}
                />
                <Input
                  label="当前主密码（修改 PIN 时可能需要）"
                  type="password"
                  value={policyMasterPwd}
                  onChange={(e) => setPolicyMasterPwd(e.target.value)}
                  placeholder="可选"
                />
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--cn-danger)]">
                  <input
                    type="checkbox"
                    checked={clearPin}
                    onChange={(e) => setClearPin(e.target.checked)}
                    className="h-4 w-4 accent-[var(--cn-danger)]"
                  />
                  清除并禁用当前 PIN
                </label>
                <Button
                  variant="primary"
                  size="sm"
                  loading={savingPolicy}
                  onClick={() => void handleSavePolicy()}
                >
                  保存安全策略
                </Button>
              </div>
            </section>
            )}

            {isTauri && open && <NativeAuthenticator />}

            {/* Instant Master Password Rotation */}
            <form
              onSubmit={(e) => void handleRotatePassword(e)}
              className="space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <KeyRound size={15} className="text-[var(--cn-accent)]" />
                  <h4 className="m-0 text-sm font-semibold text-[var(--cn-text-primary)]">
                    极速主密码轮换（密钥信封重封装）
                  </h4>
                </div>
                {rotateResult && (
                  <Badge variant="success" size="md">
                    <Zap size={12} /> 轮换 {rotateResult.workspaces_rotated} 个空间 · 耗时{" "}
                    {rotateResult.elapsed_ms} ms
                  </Badge>
                )}
              </div>

              <p className="m-0 text-xs text-[var(--cn-text-secondary)]">
                {isTauri
                  ? "采用信封加密架构，更换主密码只需毫秒级重新封装主密钥信封，无需解密重加密 GB 级本地数据库与附件。"
                  : "更改保险库主密码后，账号登录密码保持不变。"}
              </p>

              <p className="text-xs text-[var(--cn-text-secondary)]">{passwordRule}</p>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <Input
                  label="当前主密码"
                  type="password"
                  value={rotCurrentPwd}
                  onChange={(e) => setRotCurrentPwd(e.target.value)}
                />
                <Input
                  label="新主密码"
                  type="password"
                  value={rotNewPwd}
                  onChange={(e) => setRotNewPwd(e.target.value)}
                  placeholder="至少 12 个字符"
                />
                <Input
                  label="确认新主密码"
                  type="password"
                  value={rotConfirmPwd}
                  onChange={(e) => setRotConfirmPwd(e.target.value)}
                />
              </div>

              <div className="flex justify-end">
                <Button type="submit" variant="secondary" size="sm" loading={rotating}>
                  立即轮换主密码
                </Button>
              </div>
            </form>
          </div>
        )}

        {/* TAB 2: CLOUD SYNC */}
        {isTauri && tab === "sync" && (
          <div className="space-y-4">
            {/* Status overview */}
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-3.5">
              <div className="space-y-1">
                <div className="flex items-center gap-2 text-xs font-semibold text-[var(--cn-text-primary)]">
                  <span>同步状态：</span>
                  <Badge
                    variant={
                      syncStatus?.state === "error"
                        ? "danger"
                        : syncStatus?.state === "conflict_detected"
                          ? "warning"
                          : "success"
                    }
                  >
                    {syncStatus?.state ?? "idle"}
                  </Badge>
                  <Badge variant="default">
                    待推送操作：{syncStatus?.pending_ops_count ?? 0}
                  </Badge>
                </div>
                <div className="text-[11px] text-[var(--cn-text-muted)]">
                  上次同步：{formatDateTime(syncStatus?.last_synced_at)}
                  {syncStatus?.last_error ? ` · 错误：${syncStatus.last_error}` : ""}
                </div>
                <div className="break-all text-[11px] text-[var(--cn-text-muted)]">
                  当前工作空间 ID <code className="select-all">{activeWorkspaceId}</code>
                </div>
              </div>
              <Button
                variant="primary"
                size="sm"
                loading={syncing}
                disabled={!syncStatus || syncStatus.provider === "none" || joining || joinMode}
                leftIcon={<RefreshCw size={13} />}
                onClick={() => void handleSyncNow()}
              >
                立即同步
              </Button>
            </div>

            {/* Config Form */}
            <fieldset disabled={joining || savingSync || testingConn}
              className="min-w-0 space-y-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h4 className="m-0 text-sm font-semibold">
                  {joinMode ? "在本机加入已有工作空间" : "配置当前工作空间"}
                </h4>
                <Button size="sm" variant="secondary" onClick={() => selectSyncMode(!joinMode)}>
                  {joinMode ? "返回当前配置" : "从云端加入工作空间"}
                </Button>
              </div>
              {joinMode && (
                <div className="space-y-2 text-xs leading-5 text-[var(--cn-text-secondary)]">
                  <p>请先在原设备完成同步，复制上方位置显示的工作空间 ID，并填写相同的服务地址和目录前缀。加入时只读取云端数据，验证成功后将连接配置加密保存到新工作空间。</p>
                  <Input label="原设备上的工作空间 ID" value={joinId} autoComplete="off"
                    onChange={(e) => setJoinId(e.target.value)} placeholder="26 位工作空间 ID" />
                </div>
              )}
              <div className="flex flex-wrap items-center gap-2">
                {(
                  [
                    { id: "none", label: "仅本地加密（关闭同步）" },
                    { id: "web_dav", label: "WebDAV（坚果云 / Nextcloud / Alist）" },
                    { id: "s3", label: "S3 兼容对象存储（R2 / MinIO / OSS）" },
                  ] as { id: SyncProviderKind; label: string }[]
                ).filter((p) => !joinMode || p.id !== "none").map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    onClick={() => {
                      if (p.id !== provider) {
                        setProvider(p.id);
                        setSecret("");
                        setUsername("");
                        setEndpoint("");
                      }
                    }}
                    className={`rounded-md border px-3 py-1.5 text-xs font-medium ${
                      provider === p.id
                        ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)] text-[var(--cn-accent)]"
                        : "border-[var(--cn-border)] bg-[var(--cn-bg-surface)] text-[var(--cn-text-secondary)]"
                    }`}
                  >
                    {p.label}
                  </button>
                ))}
              </div>

              {provider !== "none" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <Input
                    label="服务端点 Endpoint URL"
                    value={endpoint}
                    onChange={(e) => setEndpoint(e.target.value)}
                    placeholder={
                      provider === "web_dav"
                        ? "https://dav.jianguoyun.com/dav/"
                        : "https://<account>.r2.cloudflarestorage.com"
                    }
                  />
                  <Input
                    label="远端目录前缀 Prefix"
                    value={prefix}
                    onChange={(e) => setPrefix(e.target.value)}
                    placeholder="cloudnotes/"
                  />

                  {provider === "s3" && (
                    <>
                      <Input
                        label="Bucket 名称"
                        value={bucket}
                        onChange={(e) => setBucket(e.target.value)}
                      />
                      <Input
                        label="Region"
                        value={region}
                        onChange={(e) => setRegion(e.target.value)}
                        placeholder="auto / us-east-1"
                      />
                    </>
                  )}

                  <Input
                    label={provider === "s3" ? "Access Key ID" : "用户名"}
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                  />
                  <Input
                    label={provider === "s3" ? "Secret Access Key" : "应用专用密码"}
                    type="password"
                    value={secret}
                    onChange={(e) => setSecret(e.target.value)}
                  />

                  <Input
                    label="自动同步间隔（秒）"
                    type="number"
                    min={15}
                    value={String(autoInterval)}
                    onChange={(e) => setAutoInterval(Math.max(15, Number(e.target.value) || 60))}
                  />

                  <div className="flex flex-col justify-center gap-2 pt-2 text-xs">
                    <label className="flex cursor-pointer items-center gap-2">
                      <input
                        type="checkbox"
                        checked={wifiOnly}
                        onChange={(e) => setWifiOnly(e.target.checked)}
                        className="accent-[var(--cn-accent)]"
                      />
                      <span>仅在 Wi-Fi 下同步大体积加密附件</span>
                    </label>
                    <label className="flex cursor-pointer items-center gap-2">
                      <input
                        type="checkbox"
                        checked={lazyAttachments}
                        onChange={(e) => setLazyAttachments(e.target.checked)}
                        className="accent-[var(--cn-accent)]"
                      />
                      <span>附件按需懒加载（节省移动端存储）</span>
                    </label>
                  </div>
                </div>
              )}

              {joinMode && (
                <div className="space-y-2 border-t border-[var(--cn-border)] pt-3 text-xs leading-5 text-[var(--cn-text-secondary)]">
                  <Input label="原工作空间的主密码或独立密码" type="password" autoComplete="off"
                    value={vaultPassword} onChange={(e) => setVaultPassword(e.target.value)} />
                  <p>此密码仅在本机解锁云端 vault.meta。更换过密码时，可能需要首次同步时的密码。请使用可信的 HTTPS 服务地址保护云端账号。</p>
                  <Button variant="primary" size="sm" loading={joining}
                    disabled={!joinId.trim() || !vaultPassword || !endpoint.trim() || provider === "none"
                      || (provider === "s3" && (!bucket.trim() || !username.trim() || !secret))}
                    onClick={() => void handleJoinCloud()}>
                    {joining ? "正在拉取并校验…" : "验证并加入工作空间"}
                  </Button>
                </div>
              )}
              {!joinMode && <div className="flex items-center justify-end gap-2 pt-1">
                {provider !== "none" && (
                  <Button
                    variant="secondary"
                    size="sm"
                    loading={testingConn}
                    onClick={() => void handleTestSync()}
                  >
                    测试连接
                  </Button>
                )}
                <Button
                  variant="primary"
                  size="sm"
                  loading={savingSync}
                  onClick={() => void handleSaveSync()}
                >
                  保存同步配置
                </Button>
              </div>}
            </fieldset>

            {/* Conflicts List */}
            {syncStatus && syncStatus.conflicts.length > 0 && (
              <div className="space-y-2 rounded-xl border border-[var(--cn-warning)] bg-[var(--cn-warning-soft)] p-3.5">
                <div className="flex items-center gap-2 text-xs font-semibold text-[var(--cn-warning)]">
                  <AlertTriangle size={15} />
                  检测到 {syncStatus.conflicts.length} 处同步冲突（已安全保留双方副本）
                </div>
                <div className="space-y-1.5">
                  {syncStatus.conflicts.map((c, idx) => {
                    const node = pageTree.find((n) => n.id === c.page_id);
                    return (
                      <div
                        key={`${c.block_id}-${idx}`}
                        className="flex items-center justify-between gap-2 rounded-lg bg-[var(--cn-bg-surface)] px-3 py-2 text-xs"
                      >
                        <div className="min-w-0">
                          <div className="font-medium text-[var(--cn-text-primary)]">
                            {node?.title || c.page_id}
                          </div>
                          <div className="truncate text-[11px] text-[var(--cn-text-secondary)]">
                            {c.summary} · 来源设备 {c.source_device_id}
                          </div>
                        </div>
                        <Button size="sm" variant="primary" onClick={() => void compareConflict(c.page_id, c.block_id, c.conflict_block_id)}>
                          对比合并
                        </Button>
                        <Button
                          variant="secondary"
                          size="sm"
                          onClick={() => {
                            if (!activeWorkspaceId) return;
                            openPage({
                              workspaceId: activeWorkspaceId,
                              pageId: c.page_id,
                              title: node?.title || "冲突页面",
                              icon: node?.icon ?? null,
                              blockId: c.conflict_block_id || c.block_id,
                            });
                            setOpen(false);
                          }}
                        >
                          查看冲突块
                        </Button>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
          </div>
        )}

        {/* TAB 3: IMPORT & EXPORT */}
        {tab === "port" && (
          <div className="space-y-4">
            {open && activeWorkspaceId && <DataCenter key={activeWorkspaceId} workspaceId={activeWorkspaceId} />}
            {!isTauri && <ServerBackups />}
            {/* Export Markdown */}
            <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--cn-text-primary)]">
                <Download size={15} /> {isTauri ? "导出为 Markdown 文件夹" : "下载 Markdown 和附件（ZIP 明文归档）"}
              </div>
              {isTauri && (
              <div className="flex items-end gap-2">
                <Input
                  label="输出目录"
                  value={exportMdDir}
                  onChange={(e) => setExportMdDir(e.target.value)}
                  placeholder="选择或输入本地文件夹路径"
                />
                <Button
                  variant="secondary"
                  size="md"
                  leftIcon={<FolderOpen size={14} />}
                  onClick={() => void pickDirectory(setExportMdDir)}
                >
                  浏览
                </Button>
              </div>
              )}
              <div className="flex items-center justify-between">
                <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--cn-text-secondary)]">
                  <input
                    type="checkbox"
                    checked={useWikilinks}
                    onChange={(e) => setUseWikilinks(e.target.checked)}
                    className="accent-[var(--cn-accent)]"
                  />
                  保留 Obsidian 风格双链 [[页面名]]
                </label>
                <Button
                  variant="primary"
                  size="sm"
                  loading={portBusy === "export_md"}
                  disabled={isTauri && !exportMdDir.trim()}
                  onClick={() => void runExportMarkdown()}
                >
                  导出 Markdown
                </Button>
              </div>
            </div>

            <div id="vault-backup" />
            {/* Export Encrypted Vault Backup */}
            <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--cn-text-primary)]">
                <Shield size={15} className="text-[var(--cn-success)]" /> {isTauri ? "导出端到端加密归档" : "下载加密归档"} (.cnote-vault)
              </div>
              {isTauri && (
              <div className="flex items-end gap-2">
                <Input
                  label="归档输出文件路径"
                  value={exportVaultFile}
                  onChange={(e) => setExportVaultFile(e.target.value)}
                  placeholder="例如：D:\Backups\cloudnotes.cnote-vault"
                />
                <Button
                  variant="secondary"
                  size="md"
                  leftIcon={<FolderOpen size={14} />}
                  onClick={() => void pickSaveVault()}
                >
                  选择位置
                </Button>
              </div>
              )}
              <div className="flex justify-end">
                <Button
                  variant="primary"
                  size="sm"
                  loading={portBusy === "export_vault"}
                  disabled={isTauri && !exportVaultFile.trim()}
                  onClick={() => void runExportVault()}
                >
                  导出加密备份
                </Button>
              </div>
            </div>

            {open && isTauri && activeWorkspaceId && (
              <div id="vault-restore"><RestoreVaultPanel
                key={activeWorkspaceId}
                workspaceId={activeWorkspaceId}
                busy={portBusy !== null}
                setBusy={(busy) => setPortBusy(busy ? "restore_vault" : null)}
                pickFile={(setter) => pickFile(setter, ["cnote-vault"])}
              /></div>
            )}

            {open && activeWorkspaceId && (
              <div id="vault-migration"><TransferPanel key={activeWorkspaceId} workspaceId={activeWorkspaceId} /></div>
            )}

            {/* Import Markdown Folder & Notion ZIP */}
            {isTauri && (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
                <div className="flex items-center gap-2 text-sm font-semibold text-[var(--cn-text-primary)]">
                  <Upload size={15} /> 导入 Markdown 或 Obsidian 笔记库
                </div>
                <div className="flex items-end gap-1.5">
                  <Input
                    inputSize="sm"
                    value={importMdDir}
                    onChange={(e) => setImportMdDir(e.target.value)}
                    placeholder="Obsidian / Markdown 目录路径"
                  />
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => void pickDirectory(setImportMdDir)}
                  >
                    选择
                  </Button>
                </div>
                <Button
                  variant="primary"
                  size="sm"
                  className="w-full"
                  loading={portBusy === "import_md"}
                  disabled={!importMdDir.trim()}
                  onClick={() => void runImportMarkdown()}
                >
                  开始导入 Markdown
                </Button>
              </div>

              <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
                <div className="flex items-center gap-2 text-sm font-semibold text-[var(--cn-text-primary)]">
                  <Upload size={15} /> 导入 Notion ZIP 包
                </div>
                <div className="flex items-end gap-1.5">
                  <Input
                    inputSize="sm"
                    value={importNotionFile}
                    onChange={(e) => setImportNotionFile(e.target.value)}
                    placeholder="Notion 导出的 .zip 文件路径"
                  />
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => void pickFile(setImportNotionFile, ["zip"])}
                  >
                    选择
                  </Button>
                </div>
                <Button
                  variant="primary"
                  size="sm"
                  className="w-full"
                  loading={portBusy === "import_notion"}
                  disabled={!importNotionFile.trim()}
                  onClick={() => void runImportNotion()}
                >
                  开始导入 Notion ZIP
                </Button>
              </div>
            </div>
            )}

            {lastExportResult && (
              <div className="flex items-center gap-2 rounded-lg border border-[var(--cn-success)] bg-[var(--cn-success-soft)] px-3 py-2 text-xs text-[var(--cn-text-primary)]">
                <CheckCircle2 size={15} className="text-[var(--cn-success)]" />
                <span>
                  上次导出：{lastExportResult.pages_exported} 篇文档，
                  {lastExportResult.attachments_exported} 个附件（
                  {formatBytes(lastExportResult.bytes_written)}）→ {lastExportResult.output_path}
                </span>
              </div>
            )}

            {lastImportResult && (
              <div className="space-y-1 rounded-lg border border-[var(--cn-accent)] bg-[var(--cn-accent-soft)] px-3 py-2 text-xs text-[var(--cn-text-primary)]">
                <div>
                  导入报告 · {lastImportResult.pages_imported} 个页面与文件夹，
                  {lastImportResult.blocks_imported} 个内容块，
                  {lastImportResult.attachments_imported} 个加密附件。
                </div>
                {lastImportResult.warnings.length > 0 && (
                  <details className="text-xs text-[var(--cn-warning)]">
                    <summary>需要检查的项目（{lastImportResult.warnings.length}）</summary>
                    <ol className="max-h-60 list-decimal overflow-auto pl-5">
                      {lastImportResult.warnings.map((message,i) => <li key={i} className="break-words">{message}</li>)}
                    </ol>
                  </details>
                )}
              </div>
            )}
          </div>
        )}

        {/* TAB 4: APPEARANCE & STORAGE */}
        {tab === "appearance" && (
          <div className="space-y-4">
            <DesktopUpdates />
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div>
                <div className="text-sm font-semibold text-[var(--cn-text-primary)]">
                  界面外观主题
                </div>
                <div className="text-xs text-[var(--cn-text-secondary)]">
                  选择配色，或跟随系统自动切换亮色和暗色
                </div>
              </div>
              <ThemeSwitcher value={theme} onChange={setTheme} variant="preview" />
            </div>

            {isTauri && (
            <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div className="flex items-center justify-between">
                <div>
                  <div className="text-sm font-semibold text-[var(--cn-text-primary)]">
                    系统后台持续运行与托盘驻留
                  </div>
                  <div className="text-xs text-[var(--cn-text-secondary)]">
                    关闭主窗口后自动转入系统托盘后台运行，持续提供本地 MCP 服务、全局快捷键与自动云同步（右键托盘图标可彻底退出）
                  </div>
                </div>
                <Badge variant={bgConfig.close_to_tray ? "success" : "default"} size="sm">
                  {bgConfig.close_to_tray ? "后台驻留已开启" : "关闭即退出"}
                </Badge>
              </div>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
                  <span className="font-medium text-[var(--cn-text-primary)]">
                    关闭窗口最小化到托盘
                  </span>
                  <input
                    type="checkbox"
                    disabled={savingBg}
                    checked={bgConfig.close_to_tray}
                    onChange={(e) => void handleUpdateBgConfig({ close_to_tray: e.target.checked })}
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                  />
                </label>
                <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
                  <span className="font-medium text-[var(--cn-text-primary)]">
                    后台静默自动云同步
                  </span>
                  <input
                    type="checkbox"
                    disabled={savingBg}
                    checked={bgConfig.background_auto_sync}
                    onChange={(e) =>
                      void handleUpdateBgConfig({ background_auto_sync: e.target.checked })
                    }
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                  />
                </label>
                <label className="flex cursor-pointer items-center justify-between rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)] px-3 py-2 text-xs">
                  <span className="font-medium text-[var(--cn-text-primary)]">
                    开机自动启动 (Windows)
                  </span>
                  <input
                    type="checkbox"
                    disabled={savingBg}
                    checked={bgConfig.launch_at_startup}
                    onChange={(e) =>
                      void handleUpdateBgConfig({ launch_at_startup: e.target.checked })
                    }
                    className="h-4 w-4 accent-[var(--cn-accent)]"
                  />
                </label>
              </div>
            </div>
            )}

            <div className="space-y-2.5 rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-4">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--cn-text-primary)]">
                <HardDrive size={15} /> 工作空间加密存储概览 ({workspaces.length})
              </div>
              <div className="divide-y divide-[var(--cn-border)] rounded-lg border border-[var(--cn-border)] bg-[var(--cn-bg-surface)]">
                {workspaces.map((ws) => {
                  const isEditing = editingWsId === ws.id;
                  return (
                    <div key={ws.id} className="p-3">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex items-center gap-2.5">
                          <span
                            className="h-6 w-1.5 rounded-full"
                            style={{ background: ws.accent_color || "var(--cn-accent)" }}
                          />
                          <span className="text-lg">{ws.icon || "📚"}</span>
                          <div>
                            <div className="flex items-center gap-2 text-xs font-semibold text-[var(--cn-text-primary)]">
                              <span>{ws.name}</span>
                              <Badge variant="success" size="sm">
                                {ws.key_mode === "independent_password" ? "独立密码" : "主密钥"}
                              </Badge>
                            </div>
                            <div className="text-[11px] text-[var(--cn-text-muted)]">
                              占用空间：{formatBytes(ws.disk_usage_bytes)}{isTauri && ` · 路径：${ws.local_path}`}
                            </div>
                          </div>
                        </div>
                        {!isEditing && (
                          <Button
                            variant="ghost"
                            size="sm"
                            onClick={() => {
                              setEditingWsId(ws.id);
                              setEditingWsName(ws.name);
                              setEditingWsColor(ws.accent_color || WORKSPACE_ACCENT_PRESETS[0]);
                            }}
                          >
                            自定义外观
                          </Button>
                        )}
                      </div>

                      {isEditing && (
                        <div className="mt-3 flex flex-wrap items-end gap-2 border-t border-[var(--cn-border)] pt-3">
                          <div className="min-w-[180px] flex-1">
                            <Input
                              label="名称"
                              inputSize="sm"
                              value={editingWsName}
                              onChange={(e) => setEditingWsName(e.target.value)}
                            />
                          </div>
                          <div className="flex items-center gap-1.5 pb-1">
                            {WORKSPACE_ACCENT_PRESETS.map((c) => (
                              <button
                                key={c}
                                type="button"
                                onClick={() => setEditingWsColor(c)}
                                className={`h-5 w-5 rounded-full border-2 ${
                                  editingWsColor === c
                                    ? "border-[var(--cn-text-primary)] scale-110"
                                    : "border-transparent"
                                }`}
                                style={{ background: c }}
                              />
                            ))}
                          </div>
                          <Button
                            variant="primary"
                            size="sm"
                            onClick={() => void handleSaveWorkspaceEdit(ws.id)}
                          >
                            保存
                          </Button>
                          <Button
                            variant="ghost"
                            size="sm"
                            onClick={() => setEditingWsId(null)}
                          >
                            取消
                          </Button>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        )}
        {/* TAB MCP: LOCAL MCP SERVER */}
        {isTauri && tab === "mcp" && <McpSettingsPanel workspaces={workspaces} />}
      </div>
    </Modal>
  );
}
