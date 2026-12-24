import type {
  InitMasterSecurityInput,
  InitMasterSecurityResult,
  RotateMasterPasswordInput,
  RotateMasterPasswordResult,
  SecurityPolicy,
  SecurityStatus,
  UnlockRecoveryInput,
  UpdateSecurityPolicyInput,
} from "@cloudnotes/shared-types";
import { create } from "zustand";
import { flushAllEditors } from "@/lib/editorRegistry";
import {
  formatAppError,
  getSecurityStatus,
  initMasterSecurity as ipcInitMasterSecurity,
  isTauriRuntime,
  lockClient,
  rotateMasterPassword as ipcRotateMasterPassword,
  unlockWithBiometric,
  unlockWithPassword,
  unlockWithPin,
  unlockWithRecoveryKit,
  updateSecurityPolicy as ipcUpdateSecurityPolicy,
  type SecurityLockChangedEvent,
} from "@/lib/ipc";

const DEFAULT_POLICY: SecurityPolicy = {
  pin_enabled: false,
  pin_format: "digits6",
  auto_lock_idle_secs: 300,
  deep_lock_grace_secs: 900,
  lock_on_startup: true,
  lock_on_minimize: false,
  lock_on_system_sleep: true,
  immediate_deep_lock: false,
  clear_clipboard_on_lock: true,
  exclude_from_capture: false,
  blind_quick_capture_when_locked: false,
  biometric_enabled: false,
  keychain_enabled: true,
  mobile_background_grace_secs: 30,
  android_flag_secure: true,
};

interface SecurityStoreState {
  status: SecurityStatus | null;
  loading: boolean;
  initializedOnce: boolean;
  onboardingActive: boolean;
  error: string | null;
  lastLockReason: string | null;
  isTauri: boolean;

  refreshStatus: () => Promise<SecurityStatus | null>;
  initMaster: (input: InitMasterSecurityInput) => Promise<InitMasterSecurityResult>;
  completeOnboarding: () => void;
  lock: (deep?: boolean) => Promise<void>;
  unlockPin: (pin: string) => Promise<SecurityStatus>;
  unlockPassword: (masterPassword: string) => Promise<SecurityStatus>;
  unlockBiometric: (reason?: string | null) => Promise<SecurityStatus>;
  unlockRecovery: (input: UnlockRecoveryInput) => Promise<SecurityStatus>;
  updatePolicy: (input: UpdateSecurityPolicyInput) => Promise<SecurityStatus>;
  rotateMasterPassword: (
    input: RotateMasterPasswordInput,
  ) => Promise<RotateMasterPasswordResult>;
  handleLockEvent: (event: SecurityLockChangedEvent) => void;
  clearError: () => void;
}

export const useSecurityStore = create<SecurityStoreState>((set, get) => ({
  status: null,
  loading: true,
  initializedOnce: false,
  onboardingActive: false,
  error: null,
  lastLockReason: null,
  isTauri: isTauriRuntime(),

  refreshStatus: async () => {
    set({ loading: true, error: null, isTauri: isTauriRuntime() });
    if (!isTauriRuntime()) {
      const previewStatus: SecurityStatus = {
        initialized: false,
        lock_state: "deep_locked",
        pin_enabled: false,
        pin_format: "digits6",
        biometric_available: false,
        lockout_until: null,
        failed_pin_attempts: 0,
        pin_disabled_require_master: false,
        active_workspace_id: null,
        policy: DEFAULT_POLICY,
      };
      set({
        status: previewStatus,
        loading: false,
        initializedOnce: true,
        error:
          "当前处于浏览器预览模式（非 Tauri 原生环境），本地加密引擎不可用。请通过 Tauri 桌面/移动端启动 CloudNotes。",
      });
      return previewStatus;
    }

    try {
      const status = await getSecurityStatus();
      set({
        status,
        loading: false,
        initializedOnce: true,
        onboardingActive: !status.initialized ? true : get().onboardingActive,
      });
      return status;
    } catch (err) {
      set({
        loading: false,
        initializedOnce: true,
        error: formatAppError(err),
      });
      return null;
    }
  },

  initMaster: async (input) => {
    set({ loading: true, error: null, onboardingActive: true });
    try {
      const res = await ipcInitMasterSecurity(input);
      set({
        status: res.status,
        loading: false,
        onboardingActive: true,
      });
      return res;
    } catch (err) {
      const message = formatAppError(err);
      set({ loading: false, error: message });
      throw err;
    }
  },

  completeOnboarding: () => {
    set({ onboardingActive: false });
  },

  lock: async (deep = false) => {
    // Always flush pending debounced editor mutations before locking!
    await flushAllEditors();
    set({ loading: true, error: null });
    try {
      const status = await lockClient(deep);
      set({
        status,
        loading: false,
        lastLockReason: deep ? "manual_deep_lock" : "manual_quick_lock",
      });
    } catch (err) {
      set({ loading: false, error: formatAppError(err) });
      throw err;
    }
  },

  unlockPin: async (pin) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithPin(pin);
      set({ status, loading: false, error: null });
      return status;
    } catch (err) {
      const msg = formatAppError(err);
      set({ loading: false, error: msg });
      // Refresh status so failed_pin_attempts / lockout_until / pin_disabled_require_master stay accurate
      try {
        const latest = await getSecurityStatus();
        set({ status: latest });
      } catch {
        // ignore secondary error
      }
      throw err;
    }
  },

  unlockPassword: async (masterPassword) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithPassword(masterPassword);
      set({ status, loading: false, error: null });
      return status;
    } catch (err) {
      set({ loading: false, error: formatAppError(err) });
      try {
        const latest = await getSecurityStatus();
        set({ status: latest });
      } catch {
        // ignore
      }
      throw err;
    }
  },

  unlockBiometric: async (reason) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithBiometric(reason ?? "解锁 CloudNotes 加密工作空间");
      set({ status, loading: false, error: null });
      return status;
    } catch (err) {
      set({ loading: false, error: formatAppError(err) });
      throw err;
    }
  },

  unlockRecovery: async (input) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithRecoveryKit(input);
      set({ status, loading: false, error: null });
      return status;
    } catch (err) {
      set({ loading: false, error: formatAppError(err) });
      throw err;
    }
  },

  updatePolicy: async (input) => {
    set({ error: null });
    try {
      const status = await ipcUpdateSecurityPolicy(input);
      set({ status });
      return status;
    } catch (err) {
      set({ error: formatAppError(err) });
      throw err;
    }
  },

  rotateMasterPassword: async (input) => {
    set({ error: null });
    try {
      return await ipcRotateMasterPassword(input);
    } catch (err) {
      set({ error: formatAppError(err) });
      throw err;
    }
  },

  handleLockEvent: (event) => {
    const prev = get().status;
    if (prev) {
      set({
        status: {
          ...prev,
          lock_state: event.lock_state,
          lockout_until: event.lockout_until,
        },
        lastLockReason: event.reason,
      });
    }
    // Pull full fresh SecurityStatus in background
    if (isTauriRuntime()) {
      void getSecurityStatus()
        .then((fresh) => set({ status: fresh }))
        .catch(() => {});
    }
  },

  clearError: () => set({ error: null }),
}));
