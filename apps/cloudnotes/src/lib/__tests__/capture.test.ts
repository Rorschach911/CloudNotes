import { afterEach, describe, expect, it, vi } from "vitest";
import { grayscale, parseClip, readClip, recognizeImage } from "../capture";

describe("quick capture imports", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("imports source and body as plain text, with no executable markup", async () => {
    const clip = { format: "cloudnotes.clip.v1", title: "Title", text: "<strong>content</strong>",
      url: "https://example.org/story", capturedAt: "2026-12-25T10:00:00Z" };
    const output = await readClip(new File([JSON.stringify(clip)], "note.cnclip"));
    expect(output).toContain("Title\n\n<strong>content</strong>\n\n来源 https://example.org/story");
    expect(() => parseClip("bad json")).toThrow();
    expect(() => parseClip(JSON.stringify({ ...clip, url: "file:///notes.txt" }))).toThrow();
    expect(() => parseClip(JSON.stringify({ ...clip, url: "https://user:token@example.org/" }))).toThrow();
    await expect(readClip(new File([new Uint8Array(1024 * 1024 + 1)], "huge.cnclip"))).rejects.toThrow();
  });

  it("converts local image samples to 8-bit luminance", () => {
    expect(Array.from(grayscale(new Uint8ClampedArray([0,0,0,255, 255,255,255,255, 255,0,0,255]))))
      .toEqual([0, 255, 76]);
  });

  it("uses the platform detector and releases the image without uploading it", async () => {
    const close = vi.fn();
    const fetch = vi.fn();
    vi.stubGlobal("fetch", fetch);
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ close })));
    vi.stubGlobal("TextDetector", class {
      async detect() { return [{ rawValue: "line1" }, { rawValue: "line2" }]; }
    });
    expect(await recognizeImage(new File(["stub"], "ok.png", { type: "image/png" }), "auto"))
      .toEqual("line1\nline2");
    expect(fetch).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledOnce();
    await expect(recognizeImage(new File(["stub"], "x.svg", { type: "image/svg+xml" }), "auto")).rejects.toThrow();
  });
});
