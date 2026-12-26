import { applyTheme, resolveTheme, THEME_OPTIONS } from "@cloudnotes/ui";
import { afterEach, describe, expect, it, vi } from "vitest";

const storageKey = "cloudnotes.theme.v1";

function browser() {
  const saved = new Map<string, string>();
  const style = { setProperty: vi.fn(), removeProperty: vi.fn() };
  const dataset: { theme?: string } = {};
  const media = { matches: false };
  const localStorage = {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => saved.set(key, value),
  };
  vi.stubGlobal("window", {
    innerWidth: 1280,
    localStorage,
    matchMedia: (query: string) => query === "(prefers-color-scheme: dark)" ? media : { matches: false },
  });
  vi.stubGlobal("document", { documentElement: { dataset, style } });
  return { saved, dataset, media, localStorage, style };
}

// The initial choice is read when the store module loads, just as on a page reload.
async function loadStore() {
  vi.resetModules();
  return (await import("../../stores/uiStore")).useUiStore;
}

describe("CloudNotes theme selection", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("lists 雾紫极光, switches to it immediately and restores it across reloads", async () => {
    const { saved, dataset } = browser();
    expect(THEME_OPTIONS).toContainEqual(expect.objectContaining({ mode: "klein", label: "雾紫极光" }));
    const store = await loadStore();
    expect(store.getState().theme).toBe("light");
    store.getState().setTheme("klein");
    expect(store.getState().theme).toBe("klein");
    expect(dataset.theme).toBe("klein");
    expect(saved.get(storageKey)).toBe("klein");
    const reloaded = await loadStore();
    expect(reloaded.getState().theme).toBe("klein");
    reloaded.getState().setTheme("warm");
    expect(dataset.theme).toBe("warm");
    expect(saved.get(storageKey)).toBe("warm");
  });

  it("falls back to light for an unknown saved value", async () => {
    const { saved } = browser();
    saved.set(storageKey, "unknown-theme");
    expect((await loadStore()).getState().theme).toBe("light");
  });

  it("allows switching even when the browser blocks storage", async () => {
    const { localStorage, dataset } = browser();
    const blocked = () => { throw new Error("storage unavailable"); };
    localStorage.getItem = blocked;
    localStorage.setItem = blocked;
    const store = await loadStore();
    expect(store.getState().theme).toBe("light");
    store.getState().setTheme("klein");
    expect(dataset.theme).toBe("klein");
    expect(store.getState().theme).toBe("klein");
  });

  it("keeps system as the saved choice while resolving both light and dark preferences", async () => {
    const { media, saved, dataset } = browser();
    const store = await loadStore();
    store.getState().setTheme("system");
    expect(dataset.theme).toBe("light");
    media.matches = true;
    expect(resolveTheme("system")).toBe("dark");
    applyTheme("system");
    expect(dataset.theme).toBe("dark");
    expect(resolveTheme("klein")).toBe("klein");
    expect(saved.get(storageKey)).toBe("system");
    expect((await loadStore()).getState().theme).toBe("system");
  });

  it("uses the dark accent tint for klein and clears custom accents on theme changes", () => {
    const { style } = browser();
    applyTheme("klein", "#123456");
    expect(style.setProperty).toHaveBeenCalledWith("--cn-accent-soft", "rgba(18, 52, 86, 0.18)");
    applyTheme("light");
    expect(style.removeProperty).toHaveBeenCalledWith("--cn-accent");
    expect(style.removeProperty).toHaveBeenCalledWith("--cn-accent-soft");
  });
});
