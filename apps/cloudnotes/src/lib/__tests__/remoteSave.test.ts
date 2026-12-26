import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installRemoteDownloads, saveRemoteBackup } from "../remoteSave";

const { invoke, message, session, fetchFile } = vi.hoisted(() => ({
  invoke: vi.fn(), message: vi.fn(), session: vi.fn(), fetchFile: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ message }));
vi.mock("../connection", () => ({ remoteAddress: () => "https://example.org", remoteSessionId: session }));
vi.mock("../web", () => ({
  fileBase64: async (file: File) => btoa(await file.text()),
  SESSION_ENDED: "expired", VAULT_LOCKED: "locked",
}));

class Anchor {
  download = "attachment.pdf";
  constructor(readonly href: string) {}
  closest() { return this; }
}

describe("native server downloads", () => {
  let click: (href: string) => boolean;
  let dispose: () => void;
  beforeEach(() => {
    session.mockReturnValue("active");
    vi.stubGlobal("Element", Anchor);
    vi.stubGlobal("fetch", fetchFile);
    vi.stubGlobal("document", {
      addEventListener: (_: string, listener: (e: MouseEvent) => void) => {
        click = (href) => {
          const event = new Event("click", { cancelable: true });
          Object.defineProperty(event, "target", { value: new Anchor(href) });
          listener(event as MouseEvent);
          return event.defaultPrevented;
        };
      },
      removeEventListener: vi.fn(),
    });
    dispose = installRemoteDownloads();
  });
  afterEach(() => {
    dispose();
    vi.unstubAllGlobals();
    vi.resetAllMocks();
  });
  it.each(["cn-remote://localhost", "http://cn-remote.localhost", "https://cn-remote.localhost"])(
    "sends %s attachment bytes to the OS save dialog", async (origin) => {
      fetchFile.mockResolvedValue(new Response("abc"));
      expect(click(origin + "/active/ws/file")).toBe(true);
      await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("remote_save_file", {
        name: "attachment.pdf", bytesBase64: "YWJj",
      }));
    },
  );
  it("does not fetch other links or attachments from a previous login", async () => {
    expect(click("https://cn-remote.localhost.example.org/active/ws/file")).toBe(false);
    expect(click("cn-blob://localhost/ws/file")).toBe(false);
    expect(click("cn-remote://localhost/previous/ws/file")).toBe(true);
    await vi.waitFor(() => expect(message).toHaveBeenCalledOnce());
    expect(fetchFile).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });
  it("passes only backup metadata and the current session to Rust", async () => {
    const name = "cloudnotes-1798224000000.cnserver";
    await saveRemoteBackup(name, 123);
    expect(invoke).toHaveBeenCalledWith("remote_save_backup", { name, expectedSize: 123, session: "active" });
    session.mockReturnValue(null);
    await expect(saveRemoteBackup(name, 123)).rejects.toThrow("重新登录");
    expect(invoke).toHaveBeenCalledOnce();
    expect(fetchFile).not.toHaveBeenCalled();
  });
});
