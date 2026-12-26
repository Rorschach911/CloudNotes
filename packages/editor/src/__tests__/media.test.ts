import { describe, expect, it } from "vitest";
import { blocksToTiptapDoc, tiptapDocToSnapshots } from "../codec/blockCodec";
import { EditorState, type Transaction } from "@tiptap/pm/state";
import { Schema } from "@tiptap/pm/model";
import { insertMediaFiles, pasteVideoLink, uploadedMediaNode, videoSource } from "../utils/media";

const image = {
  attachmentId: "image-123",
  blobUri: "cn-blob://localhost/workspace/image-123",
  originalName: "notes.png",
  mimeType: "image/png",
  sizeBytes: 230,
};

const video = {
  attachmentId: "video-123",
  blobUri: "cn-blob://localhost/workspace/video-123",
  originalName: "meeting.mov",
  mimeType: "video/quicktime",
  sizeBytes: 123456,
};

describe("editor media persistence", () => {
  it("round-trips inline and attached images, uploaded videos and video links", () => {
    const src = "https://cdn.example.com/meeting.webm?signature=123";
    const rows = tiptapDocToSnapshots({
      type: "doc",
      content: [
        uploadedMediaNode(image),
        uploadedMediaNode(image, true),
        uploadedMediaNode(video),
        { type: "videoBlock", attrs: { blockId: "linked-video", src } },
      ],
    });
    expect(rows.map((row) => row.block_type)).toEqual(["image", "file", "file", "video"]);
    const records = rows.map((row) => ({
      ...row,
      page_id: "page-1",
      created_at: 123,
      updated_at: 123,
      hlc: "hlc-1",
      is_deleted: false,
    }));
    const reopened = blocksToTiptapDoc(records);
    const content = reopened.content!;
    expect(content.map((node) => node.type)).toEqual(["imageBlock", "fileBlock", "fileBlock", "videoBlock"]);
    expect(content[0].attrs?.src).toBe(image.blobUri);
    expect(content[1].attrs?.originalName).toBe(image.originalName);
    expect(content[2].attrs?.sizeBytes).toBe(video.sizeBytes);
    expect(content[3].attrs?.src).toBe(src);
    expect(content[3].attrs?.attachmentId).toBeNull();
  });

  it("uses a file card for legacy local video nodes in both directions", () => {
    const attrs = { blockId: "old", attachmentId: video.attachmentId, src: video.blobUri, title: video.originalName, caption: "回顾" };
    const [saved] = tiptapDocToSnapshots({ type: "doc", content: [{ type: "videoBlock", attrs }] });
    expect(saved.block_type).toBe("file");
    const [node] = blocksToTiptapDoc([{
      ...saved, page_id: "page", created_at: 1, updated_at: 1, is_deleted: false, hlc: "hlc",
      block_type: "video", props_json: JSON.stringify(attrs),
    }]).content!;
    expect(node).toMatchObject({
      type: "fileBlock",
      attrs: { attachmentId: video.attachmentId, src: video.blobUri, originalName: video.originalName, caption: "回顾" },
    });
  });

  it("keeps files with conflicting video metadata as attachments", () => {
    expect(uploadedMediaNode({ ...video, mimeType: "audio/mp4" }).type).toBe("fileBlock");
    expect(uploadedMediaNode({ ...video, originalName: image.originalName }).type).toBe("fileBlock");
  });
});

describe("video links", () => {
  it.each([
    ["https://youtu.be/AAAAAAAA-b_?attacker=1", "https://www.youtube-nocookie.com/embed/AAAAAAAA-b_"],
    ["https://www.youtube.com/watch?v=AAAAAAAA-b_", "https://www.youtube-nocookie.com/embed/AAAAAAAA-b_"],
    ["https://m.bilibili.com/video/BV1234567890/?p=2&autoplay=1",
      "https://player.bilibili.com/player.html?autoplay=0&bvid=BV1234567890&page=2"],
    ["https://vimeo.com/12345", "https://player.vimeo.com/video/12345"],
  ])("builds a fixed player URL from %s", (link, canonical) => {
    expect(videoSource(link, true)).toEqual({ type: "embed", url: canonical });
  });

  it.each([
    "file:///tmp/notes.mp4", "blob:https://example.com/abc", "javascript:alert(1)", "data:video/mp4,",
    "cn-blob://localhost/ws/123", "http://cn-blob.localhost/workspace/123",
    "/api/blob/workspace/id", "https://nas.example/api/blob/workspace/id",
    "https://www.youtube.com/watch?v=broken", "https://www.youtube.com/watch?v=aaaaa%2Fbbb",
    "https://user:password@vimeo.com/123", "https://example.com/abc.mp4 more text",
  ])("rejects unsafe or invalid links %s", (link) => {
    expect(videoSource(link)).toBeNull();
  });

  it("preserves unrelated pasted URLs and permits explicit extensionless streams", () => {
    const src = "https://example.com/stream/56";
    expect(videoSource(src, true)).toBeNull();
    expect(videoSource(src)).toEqual({ type: "direct", url: src });
    expect(videoSource("https://www.youtube.com.example.com/watch?v=abcdefghijk", true)).toBeNull();
    expect(videoSource("https://cdn.example.com/video.MP4?k=abc", true)?.type).toBe("direct");
  });
});

function testView() {
  const media = { group: "block", atom: true, attrs: { src: { default: "" } } };
  const schema = new Schema({
    nodes: {
      doc: { content: "block+" },
      paragraph: { group: "block", content: "text*" },
      text: {},
      imageBlock: media,
      videoBlock: media,
      fileBlock: media,
    },
  });
  return {
    state: EditorState.create({ schema }),
    editable: true,
    isDestroyed: false,
    dispatch(tr: Transaction) { this.state = this.state.apply(tr); },
  };
}

describe("paste and drop in ProseMirror", () => {
  it("adds files in order, never turning a local video into a player", async () => {
    const files = [image, video].map(({ originalName }) => ({ name: originalName }) as File);
    for (const pos of [undefined, 1]) {
      const view = testView();
      await insertMediaFiles(view, files, async (file) => file.name === image.originalName ? image : video, pos);
      const types: string[] = [];
      view.state.doc.forEach((node) => { if (node.isAtom) types.push(node.type.name); });
      expect(types).toEqual(["imageBlock", "fileBlock"]);
    }
  });

  it("ignores uploads that finish after the document was closed", async () => {
    const view = testView();
    const before = view.state.doc;
    await insertMediaFiles(view, [{} as File], async () => {
      view.isDestroyed = true;
      return image;
    });
    expect(view.state.doc).toBe(before);
  });

  it("recognizes standalone video links and leaves ordinary prose alone", () => {
    const view = testView();
    const link = "https://cdn.example.com/clip.mp4";
    expect(pasteVideoLink(view, "hello " + link)).toBe(false);
    expect(pasteVideoLink(view, link)).toBe(true);
    expect(view.state.doc.firstChild?.type.name).toBe("videoBlock");
    expect(view.state.doc.firstChild?.attrs.src).toBe(link);
    const paragraph = testView();
    paragraph.dispatch(paragraph.state.tr.insertText("text"));
    expect(pasteVideoLink(paragraph, link)).toBe(false);
  });
});
