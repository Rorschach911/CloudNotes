import { useCallback, useEffect, useRef } from "react";
import {
  getBiometricPrefs,
  installBiometricWindowTracker,
  isBiometricWindowActive,
  isBiometricWindowTrackedInactive,
  isNativeWindowActive,
} from "@/lib/biometric";

export interface BiometricAutoPromptOptions {
  /** 当前界面是否具备生物认证解锁/登录条件 */
  enabled: boolean;
  /** 生物认证偏好作用域（本地模式为 null，服务器模式为服务器地址） */
  scope: string | null;
  /**
   * 是否允许在组件挂载并就绪时直接自动唤起。
   * 仅应在用户冷启动打开 App 或刚刚切回前台即进入锁屏时为 true；
   * 运行中空闲锁定、手动锁定、关闭到托盘、退出登录或会话失效时必须为 false。
   */
  allowOnMount: boolean;
  /** 实际触发系统生物认证的回调 */
  onTrigger: () => void | Promise<unknown>;
  /** 窗口从后台切回前台获得焦点后的防抖毫秒数（过滤 Cmd+Tab 快速划过等瞬态焦点抖动） */
  focusDebounceMs?: number;
}

export interface BiometricAutoPromptController {
  /** 同步最新状态（enabled / scope / allowOnMount / onTrigger）并按规则决定是否触发 */
  update(options: BiometricAutoPromptOptions): void;
  /** 窗口失焦时调用 */
  onBlur(): void;
  /** 窗口聚焦时调用 */
  onFocus(): void;
  /** 页面可见性变化时调用 */
  onVisibilityChange(): void;
  /** 标记当前锁定/登录周期已触发过生物认证（供手动点击按钮时同步调用） */
  markPrompted(): void;
  /** 销毁控制器并清理定时器 */
  dispose(): void;
}

/**
 * 纯状态机控制器（与 React 解耦，便于精确单测）：
 * 1. 绝不在应用处于后台、最小化或隐藏到托盘时弹出系统生物认证框；
 * 2. 绝不在运行中自动锁屏、手动锁屏或退出登录的瞬间立即弹出；
 * 3. 仅在用户主动打开（冷启动且前台聚焦）或锁屏后再次主动切回/激活窗口时自动唤起一次；
 * 4. 同一锁屏/登录周期内一旦自动唤起过或用户手动触发过，即使取消后窗口重获焦点也不再重复弹出。
 */
export function createBiometricAutoPromptController(
  initial: BiometricAutoPromptOptions,
): BiometricAutoPromptController {
  let enabled = initial.enabled;
  let scope = initial.scope;
  let allowOnMount = initial.allowOnMount;
  let onTrigger = initial.onTrigger;
  let focusDebounceMs = initial.focusDebounceMs ?? 120;

  let prompted = false;
  let sawInactive = isBiometricWindowTrackedInactive();
  let pendingReturnPrompt = false;
  let inFlightCheck = false;
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const clearPendingTimer = () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };

  const attemptPrompt = async () => {
    if (disposed || !enabled || prompted || inFlightCheck) return;
    if (!getBiometricPrefs(scope).autoPrompt) return;
    if (!isBiometricWindowActive()) {
      sawInactive = true;
      pendingReturnPrompt = false;
      return;
    }

    inFlightCheck = true;
    try {
      const active = await isNativeWindowActive();
      if (disposed) return;
      if (!active || !isBiometricWindowActive()) {
        sawInactive = true;
        pendingReturnPrompt = false;
        return;
      }
      if (!enabled || prompted) return;
      if (!getBiometricPrefs(scope).autoPrompt) return;

      pendingReturnPrompt = false;
      prompted = true;
      void onTrigger();
    } finally {
      inFlightCheck = false;
    }
  };

  const evaluateImmediate = () => {
    if (disposed || !enabled || prompted) return;
    if (!isBiometricWindowActive()) {
      sawInactive = true;
      pendingReturnPrompt = false;
      return;
    }
    if (!allowOnMount && !pendingReturnPrompt) return;
    void attemptPrompt();
  };

  const scheduleReturnPrompt = () => {
    if (disposed || !sawInactive || prompted) return;
    if (!isBiometricWindowActive()) return;
    clearPendingTimer();
    timer = setTimeout(() => {
      timer = null;
      if (disposed || !sawInactive || prompted) return;
      if (!isBiometricWindowActive()) return;
      sawInactive = false;
      if (!enabled) {
        // 硬件能力或绑定信息仍在加载，待 enabled 变为 true 时立刻触发一次
        pendingReturnPrompt = true;
        return;
      }
      void attemptPrompt();
    }, focusDebounceMs);
  };

  return {
    update(next) {
      enabled = next.enabled;
      scope = next.scope;
      allowOnMount = next.allowOnMount;
      onTrigger = next.onTrigger;
      focusDebounceMs = next.focusDebounceMs ?? 120;
      evaluateImmediate();
    },
    onBlur() {
      clearPendingTimer();
      pendingReturnPrompt = false;
      sawInactive = true;
    },
    onFocus() {
      scheduleReturnPrompt();
    },
    onVisibilityChange() {
      if (!isBiometricWindowActive()) {
        clearPendingTimer();
        pendingReturnPrompt = false;
        sawInactive = true;
      } else {
        scheduleReturnPrompt();
      }
    },
    markPrompted() {
      clearPendingTimer();
      pendingReturnPrompt = false;
      prompted = true;
    },
    dispose() {
      disposed = true;
      clearPendingTimer();
    },
  };
}

/** React Hook 封装：将窗口焦点与可见性生命周期绑定到生物认证自动唤起控制器。 */
export function useBiometricAutoPrompt(options: BiometricAutoPromptOptions) {
  const controllerRef = useRef<BiometricAutoPromptController | null>(null);
  if (!controllerRef.current) {
    controllerRef.current = createBiometricAutoPromptController(options);
  }

  useEffect(() => {
    installBiometricWindowTracker();
    const controller = controllerRef.current;
    if (!controller) return;

    const handleBlur = () => controller.onBlur();
    const handleFocus = () => controller.onFocus();
    const handleVisibilityChange = () => controller.onVisibilityChange();

    if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
      window.addEventListener("blur", handleBlur);
      window.addEventListener("focus", handleFocus);
    }
    if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
      document.addEventListener("visibilitychange", handleVisibilityChange);
    }

    return () => {
      if (typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener("blur", handleBlur);
        window.removeEventListener("focus", handleFocus);
      }
      if (typeof document !== "undefined" && typeof document.removeEventListener === "function") {
        document.removeEventListener("visibilitychange", handleVisibilityChange);
      }
      controller.dispose();
    };
  }, []);

  useEffect(() => {
    controllerRef.current?.update(options);
  }, [options.enabled, options.scope, options.allowOnMount, options.onTrigger, options.focusDebounceMs]);

  const markPrompted = useCallback(() => {
    controllerRef.current?.markPrompted();
  }, []);

  return { markPrompted };
}
