import type {
  InitPinSecurityInput,
  InitMasterSecurityResult,
  MigratePinSecurityInput,
  RecoverPinInput,
  SecurityStatus,
  UpdateSecurityPolicyInput,
} from "@cloudnotes/shared-types";
import { create } from "zustand";
import { flushAllEditors } from "@/lib/editorRegistry";
import {
  isBiometricCanceled,
  unlockLocalWithBiometric,
  unlockRemoteWithBiometric,
} from "@/lib/biometric";
import { setWebSession, webSessionGeneration } from "@/lib/web";
import { restoreRemoteAddress } from "@/lib/connection";
import { currentReplica, lockOffline, openOffline, unlockOffline, unlockOfflineBiometric } from "@/lib/offline";
import {
  formatAppError,
  getSecurityStatus,
  initPinSecurity,
  isTauriRuntime,
  lockClient,
  migratePinSecurity,
  recoverPin as ipcRecoverPin,
  changePin as ipcChangePin,
  type NativeVerification,
  unlockWithPin,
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
  /** 本次会话中是否已成功解锁进入过工作区（用于区分冷启动锁屏与运行中再次锁屏） */
  hasUnlockedOnce: boolean;
  isTauri: boolean;

  refreshStatus: () => Promise<SecurityStatus | null>;
  initPin: (input: InitPinSecurityInput) => Promise<InitMasterSecurityResult>;
  completeOnboarding: () => void;
  lock: (deep?: boolean) => Promise<void>;
  unlockPin: (pin: string) => Promise<SecurityStatus>;
  unlockBiometric: (reason?: string) => Promise<SecurityStatus>;
  migratePin: (input: MigratePinSecurityInput, verification?: NativeVerification) => Promise<SecurityStatus>;
  recoverPin: (input: RecoverPinInput) => Promise<SecurityStatus>;
  changePin: (currentPin: string, newPin: string) => Promise<SecurityStatus>;
  updatePolicy: (input: UpdateSecurityPolicyInput) => Promise<SecurityStatus>;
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
  hasUnlockedOnce: false,
  isTauri: isTauriRuntime(),

  refreshStatus: async () => {
    const generation = webSessionGeneration();
    set({ loading: true, error: null, isTauri: isTauriRuntime() });
    try {
      const status = await getSecurityStatus();
      if (generation !== webSessionGeneration()) return null;
      await prepareOffline(status);
      if (generation !== webSessionGeneration()) return null;
      set({
        status,
        loading: false,
        initializedOnce: true,
        onboardingActive: !status.initialized ? true : get().onboardingActive,
        hasUnlockedOnce: get().hasUnlockedOnce || status.lock_state === "unlocked",
      });
      return status;
    } catch (err) {
      if (generation !== webSessionGeneration()) return null;
      set({
        loading: false,
        initializedOnce: true,
        error: formatAppError(err),
      });
      return null;
    }
  },

  initPin: async (input) => {
    set({ loading: true, error: null, onboardingActive: true });
    try {
      const res = await initPinSecurity(input);
      await prepareOffline(res.status, input.pin);
      set({
        status: res.status,
        loading: false,
        onboardingActive: true,
        hasUnlockedOnce: get().hasUnlockedOnce || res.status.lock_state === "unlocked",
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
    const cache = currentReplica();
    if (cache) {
      // The local lock must take effect even when the server request stalls.
      get().handleLockEvent({ lock_state: "deep_locked", reason: "local_lock", lockout_until: null });
      if (cache.online && !cache.error) void lockClient(deep).catch(() => {});
      return;
    }
    set({ loading: true, error: null });
    try {
      const status = await lockClient(deep);
      set({
        status,
        loading: false,
        lastLockReason: deep ? "manual_deep_lock" : "manual_quick_lock",
        onboardingActive: false,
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

  unlockPin: (pin) => verifyPinAction(() => unlockWithPin(pin)),
  unlockBiometric: (reason) => verifyPinAction(
    () => get().isTauri ? unlockLocalWithBiometric(reason) : unlockRemoteWithBiometric(),
    undefined,
    true,
  ),
  migratePin: (input, verification) => verifyPinAction(() => migratePinSecurity(input, verification), input.pin),
  recoverPin: (input) => verifyPinAction(() => ipcRecoverPin(input), input.pin),
  changePin: (currentPin, newPin) => verifyPinAction(() => ipcChangePin(currentPin, newPin), newPin),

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

  handleLockEvent: (event) => {
    const prev = get().status;
    if (event.lock_state !== "unlocked") {
      void lockOffline().catch(err => set({ error: formatAppError(err) }));
    }
    if (prev) {
      set({
        status: {
          ...prev,
          lock_state: event.lock_state,
          lockout_until: event.lockout_until,
        },
        lastLockReason: event.reason,
        hasUnlockedOnce: get().hasUnlockedOnce || event.lock_state === "unlocked",
        onboardingActive: event.lock_state === "unlocked" && get().onboardingActive,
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

async function prepareOffline(status: SecurityStatus, pin?: string) {
  if (status.initialized && status.pin_only && status.lock_state === "unlocked") {
    await openOffline(pin);
  }
}

export async function resumeOffline(id: string, pin: string) {
  const { user, security, status } = await unlockOffline(id, pin);
  const active = security.active_workspace_id;
  if ((!active || !status.ready.includes(active)) && status.ready.length) {
    security.active_workspace_id = status.ready[0];
  }
  restoreRemoteAddress(status.address);
  setWebSession(user);
  useSecurityStore.setState({
    status: security,
    isTauri: false,
    loading: false,
    error: null,
    initializedOnce: true,
    onboardingActive: false,
    hasUnlockedOnce: security.lock_state === "unlocked",
  });
  return user;
}

export async function resumeOfflineBiometric(id: string) {
  const { user, security, status } = await unlockOfflineBiometric(id);
  const active = security.active_workspace_id;
  if ((!active || !status.ready.includes(active)) && status.ready.length) {
    security.active_workspace_id = status.ready[0];
  }
  restoreRemoteAddress(status.address);
  setWebSession(user);
  useSecurityStore.setState({
    status: security,
    isTauri: false,
    loading: false,
    error: null,
    initializedOnce: true,
    onboardingActive: false,
    hasUnlockedOnce: security.lock_state === "unlocked",
  });
  return user;
}

async function verifyPinAction(action: () => Promise<SecurityStatus>, pin?: string, silentCancel = false) {
  const { setState, getState } = useSecurityStore;
  const generation = webSessionGeneration();
  setState({ loading: true, error: null });
  try {
    const status = await action();
    if (generation !== webSessionGeneration()) throw new Error("登录会话已切换。");
    await prepareOffline(status, pin);
    if (generation !== webSessionGeneration()) throw new Error("登录会话已切换。");
    setState({
      status,
      loading: false,
      error: null,
      hasUnlockedOnce: getState().hasUnlockedOnce || status.lock_state === "unlocked",
    });
    return status;
  } catch (err) {
    if (generation !== webSessionGeneration()) throw err;
    if (silentCancel && isBiometricCanceled(err)) {
      setState({ loading: false, error: null });
      throw err;
    }
    // A wrong current PIN during a PIN change can also trigger a deep lock.
    // Refresh counters and cooldowns without adopting a different tab's unlock.
    const previous = getState().status;
    const latest = await getSecurityStatus().catch(() => null);
    if (generation !== webSessionGeneration()) throw err;
    if (previous === getState().status && latest && latest.lock_state !== "unlocked") {
      await lockOffline();
      setState({
        status: latest,
        lastLockReason: previous?.lock_state === "unlocked" ? "pin_error_lock" : getState().lastLockReason,
      });
    }
    setState({ loading: false, error: formatAppError(err) });
    throw err;
  }
}
