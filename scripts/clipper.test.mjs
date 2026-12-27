import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import vm from "node:vm";
import { capturePage, makeClip } from "../apps/clipper/capture.mjs";

test("clipper has only on-demand scripting permissions and cannot send requests", async () => {
  const manifest = JSON.parse(await readFile(new URL("../apps/clipper/manifest.json", import.meta.url), "utf8"));
  assert.deepEqual(manifest.permissions, ["activeTab", "scripting"]);
  assert.equal(manifest.host_permissions, undefined);
  assert.equal(manifest.background, undefined);
  assert.equal(manifest.content_scripts, undefined);
  assert.match(manifest.content_security_policy.extension_pages, /connect-src 'none'/);
});

test("isolated capture preserves a selection, skips controls and strips URL tokens", () => {
  const node = (text, hidden = false) => ({
    nodeValue: text,
    parentElement: {
      checkVisibility: () => true,
      closest(selector) {
        if (selector.includes("input")) return hidden ? {} : null;
        if (selector.startsWith("p,")) return this;
      },
    },
  });
  const nodes = [node("Hello"), node("personal secret", true), node("world")];
  const selected = { anchorNode: nodes[0], focusNode: nodes[2], isCollapsed: false, toString: () => "excerpt" };
  const result = vm.runInNewContext("(" + capturePage.toString() + ")()", {
    URL, location: { href: "https://name:pass@example.org/news?token=private#private" },
    window: { getSelection: () => selected }, NodeFilter: { SHOW_TEXT: 4 },
    document: {
      body: {}, title: "News", querySelectorAll: () => [],
      createTreeWalker: () => ({ nextNode: () => nodes.shift() }),
    },
  });
  assert.equal(result.title, "News");
  assert.equal(result.selection, "excerpt");
  assert.equal(result.url, "https://example.org/news");
  assert.equal(result.article, "Hello\n\nworld");
});

test("the downloadable format only accepts ordinary web sources and nonempty text", () => {
  assert.throws(() => makeClip("x", "javascript:alert(1)", "t"));
  assert.throws(() => makeClip("x", "https://example.org", " "));
  assert.throws(() => makeClip("x", "https://me:pw@example.org", "hello"));
  const when = new Date("2026-12-25T00:00:00Z");
  assert.deepEqual(makeClip("title", "https://example.org/", "body", when), {
    format: "cloudnotes.clip.v1", title: "title", url: "https://example.org/",
    text: "body", capturedAt: when.toISOString(),
  });
});
