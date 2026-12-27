import { passwordRule, validPassword } from "@/lib/password";
import { Button, EmojiPicker, Input, Modal, Popover, useToast } from "@cloudnotes/ui";
import { KeyRound, Lock, Plus } from "lucide-react";
import React, { useMemo, useState } from "react";
import { EMOJI_PRESETS, WORKSPACE_ACCENT_PRESETS } from "@/lib/format";
import { formatAppError } from "@/lib/ipc";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

export function WorkspaceModals() {
  const { pushToast } = useToast();

  const createOpen = useUiStore((s) => s.createWorkspaceOpen);
  const setCreateOpen = useUiStore((s) => s.setCreateWorkspaceOpen);
  const unlockWorkspaceId = useUiStore((s) => s.unlockWorkspaceModalId);
  const setUnlockWorkspaceId = useUiStore((s) => s.setUnlockWorkspaceModalId);

  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const createWorkspace = useWorkspaceStore((s) => s.createWorkspace);
  const unlockIndependent = useWorkspaceStore((s) => s.unlockIndependent);
  const resetForWorkspace = useTabsStore((s) => s.resetForWorkspace);

  // Create workspace state
  const [name, setName] = useState("");
  const [icon, setIcon] = useState("📚");
  const [accentColor, setAccentColor] = useState(WORKSPACE_ACCENT_PRESETS[0]);
  const [useIndependentPwd, setUseIndependentPwd] = useState(false);
  const [independentPassword, setIndependentPassword] = useState("");
  const [creating, setCreating] = useState(false);

  // Unlock workspace state
  const [unlockPwd, setUnlockPwd] = useState("");
  const [unlocking, setUnlocking] = useState(false);
  const [unlockError, setUnlockError] = useState<string | null>(null);

  const targetLockedWorkspace = useMemo(
    () => workspaces.find((w) => w.id === unlockWorkspaceId) ?? null,
    [workspaces, unlockWorkspaceId],
  );

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    if (useIndependentPwd && !validPassword(independentPassword)) {
      pushToast({ title: passwordRule, variant: "warning" });
      return;
    }

    setCreating(true);
    try {
      const ws = await createWorkspace({
        name: name.trim(),
        icon,
        accent_color: accentColor,
        independent_password: useIndependentPwd ? independentPassword : null,
      });
      resetForWorkspace(ws.id);
      pushToast({
        title: useIndependentPwd ? "已创建独立密码空间" : `已创建加密工作空间「${ws.name}」`,
        variant: "success",
      });
      setName("");
      setIndependentPassword("");
      setUseIndependentPwd(false);
      setCreateOpen(false);
    } catch (err) {
      pushToast({
        title: "创建工作空间失败",
        description: formatAppError(err),
        variant: "error",
      });
    } finally {
      setCreating(false);
    }
  };

  const handleUnlock = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!unlockWorkspaceId || !unlockPwd) return;
    setUnlocking(true);
    setUnlockError(null);
    try {
      const ws = await unlockIndependent(unlockWorkspaceId, unlockPwd);
      resetForWorkspace(ws.id);
      setUnlockPwd("");
      setUnlockWorkspaceId(null);
      pushToast({
        title: "已解锁独立密码空间",
        variant: "success",
      });
    } catch (err) {
      setUnlockError(formatAppError(err));
    } finally {
      setUnlocking(false);
    }
  };

  return (
    <>
      {/* Create Workspace Modal */}
      <Modal
        open={createOpen}
        onClose={() => setCreateOpen(false)}
        size="md"
        title={
          <span className="flex items-center gap-2">
            <Plus size={16} /> 新建加密工作空间
          </span>
        }
        footer={
          <>
            <Button variant="ghost" size="sm" onClick={() => setCreateOpen(false)}>
              取消
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={creating}
              disabled={!name.trim()}
              onClick={(e) => void handleCreate(e)}
            >
              创建工作空间
            </Button>
          </>
        }
      >
        <form onSubmit={(e) => void handleCreate(e)} className="space-y-4">
          <Input
            label="工作空间名称"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="例如：私密保险箱 / 项目档案"
            autoFocus
          />

          <div>
            <div className="mb-1.5 text-xs font-medium text-[var(--cn-text-secondary)]">
              图标
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {EMOJI_PRESETS.slice(0, 10).map((em) => (
                <button
                  key={em}
                  type="button"
                  onClick={() => setIcon(em)}
                  className={`flex h-8 w-8 items-center justify-center rounded-md border text-base ${
                    icon === em
                      ? "border-[var(--cn-accent)] bg-[var(--cn-accent-soft)]"
                      : "border-[var(--cn-border)] bg-[var(--cn-bg-elevated)]"
                  }`}
                >
                  {em}
                </button>
              ))}
              <Popover
                trigger={
                  <button
                    type="button"
                    className="flex h-8 items-center gap-1 rounded-md border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] px-2 text-xs text-[var(--cn-text-secondary)] hover:border-[var(--cn-accent)]"
                  >
                    <span>{icon}</span>
                    <span>更多 Emoji...</span>
                  </button>
                }
                content={(close) => (
                  <EmojiPicker
                    autoFocusSearch
                    onSelect={(em) => {
                      setIcon(em);
                      close();
                    }}
                  />
                )}
              />
            </div>
          </div>

          <div>
            <div className="mb-1.5 text-xs font-medium text-[var(--cn-text-secondary)]">
              顶部主题色条
            </div>
            <div className="flex flex-wrap gap-2">
              {WORKSPACE_ACCENT_PRESETS.map((color) => (
                <button
                  key={color}
                  type="button"
                  onClick={() => setAccentColor(color)}
                  className={`h-7 w-7 rounded-full border-2 transition-transform ${
                    accentColor === color ? "scale-110 border-[var(--cn-text-primary)]" : "border-transparent"
                  }`}
                  style={{ background: color }}
                  aria-label={color}
                />
              ))}
            </div>
          </div>

          <div className="rounded-xl border border-[var(--cn-border)] bg-[var(--cn-bg-elevated)] p-3.5">
            <label className="flex cursor-pointer items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Lock size={15} className="text-[var(--cn-warning)]" />
                <div>
                  <div className="text-xs font-semibold text-[var(--cn-text-primary)]">
                    启用独立加密密码（可选）
                  </div>
                  <div className="text-[11px] text-[var(--cn-text-secondary)]">
                    与主密码隔离派生独立数据密钥，切换进入时需单独验证密码
                  </div>
                </div>
              </div>
              <input
                type="checkbox"
                checked={useIndependentPwd}
                onChange={(e) => setUseIndependentPwd(e.target.checked)}
                className="h-4 w-4 accent-[var(--cn-accent)]"
              />
            </label>

            {useIndependentPwd && (
              <div className="mt-3">
                <Input
                  label={`独立密码 · ${passwordRule}`}
                  type="password"
                  value={independentPassword}
                  onChange={(e) => setIndependentPassword(e.target.value)}
                  placeholder="至少 12 个字符"
                  leftIcon={<KeyRound size={14} />}
                />
              </div>
            )}
          </div>
        </form>
      </Modal>

      {/* Unlock Independent Workspace Modal */}
      <Modal
        open={Boolean(unlockWorkspaceId)}
        onClose={() => {
          setUnlockWorkspaceId(null);
          setUnlockPwd("");
          setUnlockError(null);
        }}
        size="sm"
        title={
          <span className="flex items-center gap-2">
            <Lock size={16} className="text-[var(--cn-warning)]" />
            解锁独立加密空间
          </span>
        }
        footer={
          <>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => {
                setUnlockWorkspaceId(null);
                setUnlockPwd("");
                setUnlockError(null);
              }}
            >
              取消
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={unlocking}
              disabled={!unlockPwd}
              onClick={(e) => void handleUnlock(e)}
            >
              验证并解锁
            </Button>
          </>
        }
      >
        <form onSubmit={(e) => void handleUnlock(e)} className="space-y-3">
          <div className="text-xs text-[var(--cn-text-secondary)]">
            请输入工作空间{" "}
            <strong className="text-[var(--cn-text-primary)]">
              {targetLockedWorkspace?.icon || "📚"} {targetLockedWorkspace?.name}
            </strong>{" "}
            的独立密码：
          </div>
          <Input
            type="password"
            value={unlockPwd}
            onChange={(e) => setUnlockPwd(e.target.value)}
            placeholder="输入独立密码"
            error={unlockError ?? undefined}
            autoFocus
          />
        </form>
      </Modal>
    </>
  );
}
