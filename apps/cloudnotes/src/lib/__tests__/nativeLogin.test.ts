import { afterEach, describe, expect, it, vi } from "vitest";
import { validPassword, validPin } from "../password";
import { loginChallenge, unlockWithBiometric, unlockWithPassword, unlockWithPin, unlockWithRecoveryKit } from "../ipc";

describe("CloudNotes credential policy", () => {
  it("accepts any three classes and counts Unicode code points", () => {
    for (const password of ["Abcdefghij12", "ABCDEF01234!", "abcdefghijk。1", "Abcdefghijk@"]) {
      expect(validPassword(password)).toBe(true);
    }
    for (const password of ["Abcd12345!", "Abcdefghijkl", "abcdef   123", "123456789abc中文", "Ab12345678🔐"]) {
      expect(validPassword(password)).toBe(false);
    }
  });

  it("requires exactly six ASCII digits, preserving initial zeroes", () => {
    expect(validPin("000123")).toBe(true);
    for (const pin of ["1234", "12345a", " 123456", "1234567", "１２３４５６"]) {
      expect(validPin(pin)).toBe(false);
    }
  });
});

describe("Native Tauri login", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("passes verification through every native unlock path", async () => {
    const invoke = vi.fn().mockResolvedValue({});
    vi.stubGlobal("window", { __TAURI_INTERNALS__: { invoke } });
    await loginChallenge();
    expect(invoke).toHaveBeenCalledWith("login_challenge", expect.anything(), undefined);
    const verification = { id: "challenge", answer: "31", code: "098765" };
    await unlockWithPassword("existing", verification);
    await unlockWithPin("1234", verification);
    await unlockWithBiometric(null, verification);
    await unlockWithRecoveryKit({
      mnemonic_words: [], new_master_password: "Replacement12", new_pin: null, new_pin_format: null,
    }, verification);
    for (const path of ["password", "pin", "biometric", "recovery_kit"]) {
      expect(invoke).toHaveBeenCalledWith("unlock_with_" + path, expect.objectContaining({ verification }), undefined);
    }
  });
});
