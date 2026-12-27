import { invoke } from "@tauri-apps/api/core";

export interface ShareBridge {
  postMessage(message: string): void;
  onmessage: ((event: MessageEvent<string>) => void) | null;
}

export function iosShareBridge(report: (error: unknown) => void,
  send = (message: string) => invoke<string | null>("ios_share_message", { message })): ShareBridge {
  let generation = 0;
  let current: string | undefined;
  let timer: ReturnType<typeof setInterval> | undefined;
  let busy = false;
  let failed = false;
  const run = async (message: string) => {
    const epoch = generation;
    if (busy || !bridge.onmessage) return;
    busy = true;
    let reply: string | undefined;
    try {
      const data = await send(message);
      if (epoch !== generation) return;
      failed = false;
      if (message.startsWith("done:")) current = undefined;
      if (data) {
        const item = JSON.parse(data);
        if ("file" in item) current = item.id;
        reply = data;
      }
    } catch (cause) {
      if (epoch !== generation) return;
      if (message.startsWith("read:")) {
        reply = JSON.stringify({ id: current, error: "读取失败，请确认设备已解锁，且暂存未超过 24 小时。" });
      } else if (!failed) {
        failed = true;
        report(cause);
      }
    } finally {
      if (epoch === generation) busy = false;
    }
    // A quick-capture offer can synchronously start its acknowledgement.
    if (reply) bridge.onmessage?.(new MessageEvent("message", { data: reply }));
    if (epoch === generation && message.startsWith("done:") && !current) poll();
  };
  function poll() {
    if (!current && !document.hidden) void run("watch");
  }
  const bridge: ShareBridge = {
    onmessage: null,
    postMessage(message) {
      if (message === "pause") {
        generation++;
        clearInterval(timer);
        timer = undefined;
        busy = false;
        current = undefined;
        document.removeEventListener("visibilitychange", poll);
      } else if (message === "watch") {
        // An AppIntent can finish just after the webview returns to foreground.
        timer ??= setInterval(poll, 3000);
        document.addEventListener("visibilitychange", poll);
        poll();
      } else if (current && (message === "read:" + current || message === "done:" + current)) {
        void run(message);
      }
    },
  };
  return bridge;
}
