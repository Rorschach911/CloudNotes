import { afterEach, describe, expect, it, vi } from "vitest";
import {
  biometricLabel,
  getBiometricCapability,
  getBiometricPrefs,
  isBiometricCanceled,
  resetBiometricCapabilityCache,
  saveBiometricPrefs,
} from "../biometric";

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
});
