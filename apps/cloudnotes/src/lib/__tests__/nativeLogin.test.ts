import { afterEach, describe, expect, it, vi } from "vitest";
import { recoveryWords, validPassword, validPin } from "../password";
import { changePin, initPinSecurity, loginChallenge, migratePinSecurity, recoverPin, unlockWithPin } from "../ipc";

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

  it("keeps the native verification challenge confined to legacy migration", async () => {
    const invoke = vi.fn().mockResolvedValue({});
    vi.stubGlobal("window", { __TAURI_INTERNALS__: { invoke } });
    const pin = "001234";
    const init = { pin, initial_workspace_name: "notes" };
    const migration = { pin, master_password: "existing" };
    const verification = { id: "challenge", answer: "31", code: "098765" };
    const words = Array.from({ length: 24 }, (_, i) => (i % 2 ? "apple" : "banana"));
    const numbered = words.map((w, i) => (i + 1) + ". " + w).join("  ");
    expect(recoveryWords(numbered)).toEqual(words);
    const recovery = { mnemonic_words: words, pin };
    await initPinSecurity(init);
    await loginChallenge();
    await migratePinSecurity(migration, verification);
    await unlockWithPin(pin);
    await recoverPin(recovery);
    await changePin(pin, "001235");
    expect(invoke.mock.calls.map(([cmd, args]) => [cmd, args])).toEqual([
      ["init_pin_security", { input: init }],
      ["login_challenge", {}],
      ["migrate_pin_security", { input: migration, verification }],
      ["unlock_with_pin", { pin }],
      ["recover_pin", { input: recovery }],
      ["change_pin", { currentPin: pin, newPin: "001235" }],
    ]);
  });
});
