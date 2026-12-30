import { afterEach, describe, expect, it, vi } from "vitest";
import {
  biometricLabel,
  getBiometricCapability,
  getBiometricPrefs,
  isBiometricCanceled,
  loginWithBiometric,
  resetBiometricCapabilityCache,
  saveBiometricPrefs,
} from "../biometric";
import { SESSION_ENDED, watchWebSession } from "../web";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

function mockStorage() {
  const map = new Map<string, string>();
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => { map.set(k, v); },
    removeItem: (k: string) => { map.delete(k); },
  };
}

describe("biometric helpers and preferences", () => {
  afterEach(() => {
    resetBiometricCapabilityCache();
    vi.unstubAllGlobals();
  });

  it("isolates biometric preferences per server address and defaults autoPrompt to true", () => {
    const localStorage = mockStorage();
    vi.stubGlobal("window", { localStorage });

    expect(getBiometricPrefs("https://a.example.com")).toEqual({
      autoPrompt: true,
      pinUnlock: true,
      dismissedEnrollUserId: undefined,
    });

    saveBiometricPrefs({ autoPrompt: false, dismissedEnrollUserId: "u1" }, "https://a.example.com");
    expect(getBiometricPrefs("https://a.example.com")).toEqual({
      autoPrompt: false,
      pinUnlock: true,
      dismissedEnrollUserId: "u1",
    });
    // 另一台服务器与本地模式保持默认隔离
    expect(getBiometricPrefs("https://b.example.com").autoPrompt).toBe(true);
    expect(getBiometricPrefs(null).autoPrompt).toBe(true);
  });

  it("formats hardware labels and detects cancellation errors", async () => {
    vi.stubGlobal("window", {});
    expect(biometricLabel({ available: true, kind: "touch_id", label: "触控 ID", platform: "macos" })).toBe("触控 ID");
    expect(biometricLabel({ available: true, kind: "face_id", label: "面容 ID", platform: "ios" })).toBe("面容 ID");
    expect(biometricLabel(null)).toBe("指纹 / 面容认证");

    expect(isBiometricCanceled("BIOMETRIC_CANCELED")).toBe(true);
    expect(isBiometricCanceled(new Error("BIOMETRIC_CANCELED"))).toBe(true);
    expect(isBiometricCanceled(new Error("验证失败"))).toBe(false);

    // 浏览器环境始终返回不可用
    const cap = await getBiometricCapability(true);
    expect(cap.available).toBe(false);
    expect(cap.platform).toBe("web");
  });

  it("never broadcasts SESSION_ENDED back to the same tab after biometric login", async () => {
    const channels: Array<{ postMessage: (d: unknown) => void; onmessage: ((e: { data: unknown }) => void) | null }> = [];
    class FakeBroadcastChannel {
      onmessage: ((e: { data: unknown }) => void) | null = null;
      constructor() { channels.push(this); }
      postMessage(data: unknown) {
        // 标准 BroadcastChannel 规范：通知同源的其他实例，但不通知自身
        for (const ch of channels) {
          if (ch !== this) ch.onmessage?.({ data });
        }
      }
      close() {
        const idx = channels.indexOf(this);
        if (idx >= 0) channels.splice(idx, 1);
      }
    }
    const dispatched: string[] = [];
    const user = { id: "owner", username: "admin", session_id: "sess-bio-1", admin: true, totp: false, must_change: false, quota_mb: 0, used_bytes: 0 };
    vi.stubGlobal("window", {
      __TAURI_INTERNALS__: {},
      BroadcastChannel: FakeBroadcastChannel,
      dispatchEvent: (ev: Event) => { dispatched.push(ev.type); return true; },
    });
    vi.stubGlobal("BroadcastChannel", FakeBroadcastChannel);
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(
      new Response(JSON.stringify(user), { status: 200, headers: { "Content-Type": "application/json" } }),
    ));
    invokeMock.mockResolvedValueOnce({ status: 200, body: JSON.stringify(user) });

    const stop = watchWebSession();
    try {
      const loggedIn = await loginWithBiometric("https://notes.example.com");
      expect(loggedIn.session_id).toBe("sess-bio-1");
      // 关键断言：本页绝不能收到 SESSION_ENDED 而被踢回登录页
      expect(dispatched).not.toContain(SESSION_ENDED);
    } finally {
      stop();
    }
  });
});
