interface NetworkPermission {
  postMessage(message: "request"): void;
  onmessage: ((event: MessageEvent<string>) => void) | null;
}

// Only request Android's Nearby Devices permission for a local server that
// the user chose (including a saved auto-connect address).
export function localServer(address: string) {
  let url: URL;
  try { url = new URL(address); } catch { return false; }
  if (!["http:", "https:"].includes(url.protocol) || url.pathname !== "/" ||
      url.username || url.password || url.search || url.hash) return false;
  const host = url.hostname;
  if (/^\d+\.\d+\.\d+\.\d+$/.test(host)) {
    const [a, b] = host.split(".").map(Number);
    return a === 10 || (a === 192 && b === 168) || (a === 172 && b >= 16 && b <= 31) ||
      (a === 100 && b >= 64 && b <= 127) || (url.protocol === "https:" && a === 169 && b === 254);
  }
  if (/^\[f[cd][\da-f]{2}:/.test(host)) return true;
  return url.protocol === "https:" && (/^\[fe[89ab][\da-f]:/.test(host) || /\.local\.?$/.test(host));
}

let pending: Promise<void> | undefined;

export async function requestAndroidNetwork(address: string) {
  const bridge = (window as Window & { cloudNotesNetwork?: NetworkPermission }).cloudNotesNetwork;
  if (!bridge || !("__TAURI_INTERNALS__" in window) || window.top !== window ||
      !["http://tauri.localhost", "https://tauri.localhost"].includes(window.location.origin) ||
      !localServer(address)) return;
  if (pending) return pending;
  pending = new Promise<void>((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error("等待本地网络权限超时，请重试。")), 90_000);
    bridge.onmessage = ({ data }) => {
      clearTimeout(timeout);
      if (data === "granted") resolve();
      else if (data === "busy") reject(new Error("请先完成系统权限确认。"));
      else reject(new Error("连接局域网服务器需要本地网络权限，请在 Android 应用设置中允许访问附近的设备。"));
    };
    bridge.postMessage("request");
  }).finally(() => {
    bridge.onmessage = null;
    pending = undefined;
  });
  return pending;
}
