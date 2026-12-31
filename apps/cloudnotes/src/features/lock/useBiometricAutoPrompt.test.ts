import { afterEach, describe, expect, it, vi } from "vitest";
import {
  resetBiometricCapabilityCache,
  resetBiometricWindowTrackerForTests,
  saveBiometricPrefs,
} from "@/lib/biometric";
import { createBiometricAutoPromptController } from "./useBiometricAutoPrompt";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

interface MockWindowEnv {
  setFocused(v: boolean): void;
  setHidden(v: boolean): void;
  emitWindow(event: "focus" | "blur"): void;
  emitVisibility(): void;
}

function setupMockEnv(opts: { focused: boolean; hidden: boolean; nativeActive?: boolean }): MockWindowEnv {
  let focused = opts.focused;
  let hidden = opts.hidden;
  const winListeners = new Map<string, Set<() => void>>();
  const docListeners = new Map<string, Set<() => void>>();
  const storage = new Map<string, string>();

  const add = (map: Map<string, Set<() => void>>, ev: string, fn: () => void) => {
    let set = map.get(ev);
    if (!set) {
      set = new Set();
      map.set(ev, set);
    }
    set.add(fn);
  };

  vi.stubGlobal("window", {
    __TAURI_INTERNALS__: {},
    localStorage: {
      getItem: (k: string) => storage.get(k) ?? null,
      setItem: (k: string, v: string) => { storage.set(k, v); },
      removeItem: (k: string) => { storage.delete(k); },
    },
    addEventListener: (ev: string, fn: () => void) => add(winListeners, ev, fn),
    removeEventListener: (ev: string, fn: () => void) => winListeners.get(ev)?.delete(fn),
  });

  vi.stubGlobal("document", {
    get hidden() { return hidden; },
    get visibilityState() { return hidden ? "hidden" : "visible"; },
    hasFocus: () => focused,
    addEventListener: (ev: string, fn: () => void) => add(docListeners, ev, fn),
    removeEventListener: (ev: string, fn: () => void) => docListeners.get(ev)?.delete(fn),
  });

  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "biometric_window_active") {
      return Promise.resolve(opts.nativeActive ?? (focused && !hidden));
    }
    return Promise.resolve(null);
  });

  return {
    setFocused(v: boolean) { focused = v; },
    setHidden(v: boolean) { hidden = v; },
    emitWindow(event: "focus" | "blur") {
      for (const fn of winListeners.get(event) ?? []) fn();
    },
    emitVisibility() {
      for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    },
  };
}

async function flushMicrotasks() {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
}

describe("useBiometricAutoPrompt controller", () => {
  afterEach(() => {
    vi.useRealTimers();
    invokeMock.mockReset();
    resetBiometricCapabilityCache();
    resetBiometricWindowTrackerForTests();
    vi.unstubAllGlobals();
  });

  it("冷启动且窗口在前台聚焦时自动唤起一次", async () => {
    setupMockEnv({ focused: true, hidden: false });
    const onTrigger = vi.fn();
    const ctrl = createBiometricAutoPromptController({
      enabled: true,
      scope: "https://notes.example.com",
      allowOnMount: true,
      onTrigger,
    });
    ctrl.update({ enabled: true, scope: "https://notes.example.com", allowOnMount: true, onTrigger });
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(1);
    ctrl.dispose();
  });

  it("后台自动锁屏或隐藏在托盘时绝不自动弹出，仅在用户再次主动切回窗口时弹出一次", async () => {
    vi.useFakeTimers();
    const env = setupMockEnv({ focused: false, hidden: true });
    const onTrigger = vi.fn();
    const options = {
      enabled: true,
      scope: "https://notes.example.com",
      allowOnMount: false,
      onTrigger,
      focusDebounceMs: 120,
    };

    const ctrl = createBiometricAutoPromptController(options);
    ctrl.update(options);
    await flushMicrotasks();
    vi.advanceTimersByTime(60_000);
    await flushMicrotasks();
    // 后台等待再久也绝不弹窗
    expect(onTrigger).toHaveBeenCalledTimes(0);

    // 用户点击 Dock / 菜单栏切回 CloudNotes 窗口
    env.setHidden(false);
    env.setFocused(true);
    env.emitVisibility();
    env.emitWindow("focus");
    ctrl.onVisibilityChange();
    ctrl.onFocus();
    vi.advanceTimersByTime(120);
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(1);

    // 用户在系统指纹框点了取消 -> 焦点回到窗口 -> 绝不再二次弹出
    ctrl.onBlur();
    ctrl.onFocus();
    vi.advanceTimersByTime(500);
    await flushMicrotasks();
    expect(onTrigger).toHaveBeenCalledTimes(1);
    ctrl.dispose();
  });

  it("运行中空闲自动锁定、手动锁定或退出登录时（窗口停留在前台）绝不立即弹出，离开再切回才弹", async () => {
    vi.useFakeTimers();
    const env = setupMockEnv({ focused: true, hidden: false });
    const onTrigger = vi.fn();
    const options = {
      enabled: true,
      scope: "https://notes.example.com",
      allowOnMount: false,
      onTrigger,
      focusDebounceMs: 120,
    };

    const ctrl = createBiometricAutoPromptController(options);
    ctrl.update(options);
    await flushMicrotasks();
    vi.advanceTimersByTime(300_000);
    await flushMicrotasks();
    // 刚锁定/退出登录或无人桌面久置时，绝不自动弹出
    expect(onTrigger).toHaveBeenCalledTimes(0);

    // 用户切去别的软件，再切回 CloudNotes
    env.setFocused(false);
    ctrl.onBlur();
    env.setFocused(true);
    ctrl.onFocus();
    vi.advanceTimersByTime(120);
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(1);
    ctrl.dispose();
  });

  it("原生窗口状态报告为隐藏/未聚焦时（即使 WebView hasFocus 假阳性）仍坚决拦截不弹窗", async () => {
    setupMockEnv({ focused: true, hidden: false, nativeActive: false });
    const onTrigger = vi.fn();
    const ctrl = createBiometricAutoPromptController({
      enabled: true,
      scope: null,
      allowOnMount: true,
      onTrigger,
    });
    ctrl.update({ enabled: true, scope: null, allowOnMount: true, onTrigger });
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(0);
    ctrl.dispose();
  });

  it("Cmd+Tab 快速划过窗口（未满防抖时间即失焦）不会误弹指纹框", async () => {
    vi.useFakeTimers();
    const env = setupMockEnv({ focused: false, hidden: false });
    const onTrigger = vi.fn();
    const options = {
      enabled: true,
      scope: "https://notes.example.com",
      allowOnMount: false,
      onTrigger,
      focusDebounceMs: 120,
    };

    const ctrl = createBiometricAutoPromptController(options);
    ctrl.update(options);
    env.setFocused(true);
    ctrl.onFocus();
    vi.advanceTimersByTime(50);
    env.setFocused(false);
    ctrl.onBlur();
    vi.advanceTimersByTime(300);
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(0);
    ctrl.dispose();
  });

  it("用户手动点击按钮触发后标记 markPrompted，即使之后切换窗口也不再自动弹出", async () => {
    vi.useFakeTimers();
    const env = setupMockEnv({ focused: true, hidden: false });
    const onTrigger = vi.fn();
    const options = {
      enabled: true,
      scope: "https://notes.example.com",
      allowOnMount: false,
      onTrigger,
      focusDebounceMs: 120,
    };

    const ctrl = createBiometricAutoPromptController(options);
    ctrl.update(options);
    ctrl.markPrompted();

    env.setFocused(false);
    ctrl.onBlur();
    env.setFocused(true);
    ctrl.onFocus();
    vi.advanceTimersByTime(500);
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(0);
    ctrl.dispose();
  });

  it("关闭 autoPrompt 偏好后，冷启动或切回窗口均不自动弹出", async () => {
    vi.useFakeTimers();
    const env = setupMockEnv({ focused: true, hidden: false });
    saveBiometricPrefs({ autoPrompt: false }, "https://notes.example.com");
    const onTrigger = vi.fn();
    const options = {
      enabled: true,
      scope: "https://notes.example.com",
      allowOnMount: true,
      onTrigger,
      focusDebounceMs: 120,
    };

    const ctrl = createBiometricAutoPromptController(options);
    ctrl.update(options);
    await flushMicrotasks();
    env.setFocused(false);
    ctrl.onBlur();
    env.setFocused(true);
    ctrl.onFocus();
    vi.advanceTimersByTime(300);
    await flushMicrotasks();

    expect(onTrigger).toHaveBeenCalledTimes(0);
    ctrl.dispose();
  });
});
