import { describe, expect, it } from "vitest";
import { draftCipher } from "./offlineDraft";

describe("encrypted offline recovery", () => {
  it("round trips a draft with a fresh nonce and binds its original pane and revision", async () => {
    const raw = Array.from(crypto.getRandomValues(new Uint8Array(32)));
    const copy = [...raw];
    const cipher = await draftCipher(raw, "workspace/page/left");
    expect(raw.every(byte => byte === 0)).toBe(true);
    const draft = { id: "draft-1", base_hlc: "h1", doc_json: '{"type":"doc","content":["private text"]}' };
    const record = await cipher.seal(draft);
    expect(new TextDecoder().decode(record.ciphertext)).not.toContain("private text");
    expect((await cipher.seal(draft)).iv).not.toEqual(record.iv);
    expect(await cipher.open(record)).toEqual(draft);
    await expect(cipher.open({ ...record, id: "draft-2" })).rejects.toThrow();
    const otherPane = await draftCipher(copy, "workspace/page/right");
    await expect(otherPane.open(record)).rejects.toThrow();
  });
});
