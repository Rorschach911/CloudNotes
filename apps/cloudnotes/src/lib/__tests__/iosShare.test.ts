import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { iosShareBridge } from "../iosShare";

describe("iOS unlocked inbox", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("document", Object.assign(new EventTarget(), { hidden: false }));
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("requests bytes only for an acknowledged offer and drops late responses on lock", async () => {
    let resolveFile!: (reply: string) => void;
    const send = vi.fn(async (message: string) => message === "watch"
      ? JSON.stringify({ id: "test", file: true, text: "" }) : new Promise<string>((resolve) => { resolveFile = resolve; }));
    const bridge = iosShareBridge(vi.fn(), send);
    const receive = vi.fn();
    bridge.onmessage = receive;
    bridge.postMessage("watch");
    await vi.advanceTimersByTimeAsync(9000);
    bridge.postMessage("read:wrong");
    expect(send).toHaveBeenCalledTimes(1);
    bridge.postMessage("read:test");
    expect(send).toHaveBeenLastCalledWith("read:test");
    bridge.postMessage("pause");
    resolveFile(JSON.stringify({ id: "test", data: "xyz" }));
    await vi.advanceTimersByTimeAsync(3000);
    expect(receive).toHaveBeenCalledOnce();
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("accepts a widget signal, then checks the next queued item without duplicate delivery", async () => {
    const send = vi.fn().mockResolvedValueOnce('{"id":"quick","text":"","file":false}')
      .mockResolvedValueOnce(null).mockResolvedValueOnce('{"id":"next","text":"hello","file":false}');
    const bridge = iosShareBridge(vi.fn(), send);
    const ids: string[] = [];
    bridge.onmessage = ({ data }) => {
      const { id } = JSON.parse(data);
      ids.push(id);
      if (id === "quick") bridge.postMessage("done:quick");
    };
    bridge.postMessage("watch");
    await vi.advanceTimersByTimeAsync(6000);
    expect(ids).toEqual(["quick", "next"]);
    expect(send.mock.calls.flat()).toEqual(["watch", "done:quick", "watch"]);
    bridge.postMessage("pause");
  });
});
