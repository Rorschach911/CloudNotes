import type {
  InitMasterSecurityInput,
  InitMasterSecurityResult,
  RotateMasterPasswordInput,
  RotateMasterPasswordResult,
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
  type NativeVerification,
  unlockWithBiometric,
  unlockWithPassword,
  unlockWithPin,
  unlockWithRecoveryKit,
  updateSecurityPolicy as ipcUpdateSecurityPolicy,
  type SecurityLockChangedEvent,
} from "@/lib/ipc";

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
  unlockPin: (pin: string, verification?: NativeVerification) => Promise<SecurityStatus>;
  unlockPassword: (masterPassword: string, verification?: NativeVerification) => Promise<SecurityStatus>;
  unlockBiometric: (reason?: string | null, verification?: NativeVerification) => Promise<SecurityStatus>;
  unlockRecovery: (input: UnlockRecoveryInput, verification?: NativeVerification) => Promise<SecurityStatus>;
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
      if (!isTauriRuntime()) {
        get().handleLockEvent({ lock_state: "deep_locked", reason: "lock_failed", lockout_until: null });
        return;
      }
      throw err;
    }
  },

  unlockPin: async (pin, verification) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithPin(pin, verification);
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

  unlockPassword: async (masterPassword, verification) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithPassword(masterPassword, verification);
      set({ status, loading: false, error: null });
      return status;
    } catch (err) {
      set({ loading: false, error: formatAppError(err) });
      try {
        const latest = await getSecurityStatus();
        if (isTauriRuntime() || latest.lock_state !== "unlocked") set({ status: latest });
      } catch {
        // ignore
      }
      throw err;
    }
  },

  unlockBiometric: async (reason, verification) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithBiometric(reason ?? "解锁 CloudNotes 加密工作空间", verification);
      set({ status, loading: false, error: null });
      return status;
    } catch (err) {
      set({ loading: false, error: formatAppError(err) });
      throw err;
    }
  },

  unlockRecovery: async (input, verification) => {
    set({ loading: true, error: null });
    try {
      const status = await unlockWithRecoveryKit(input, verification);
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
        onboardingActive: !isTauriRuntime() && event.lock_state !== "unlocked" ? false : get().onboardingActive,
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
