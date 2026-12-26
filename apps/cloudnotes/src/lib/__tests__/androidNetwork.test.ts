import { afterEach, describe, expect, it, vi } from "vitest";
import { localServer, requestAndroidNetwork } from "../androidNetwork";
import { connect } from "../connection";

function android(origin = "http://tauri.localhost") {
  const network = { postMessage: vi.fn(), onmessage: null as null | ((event: {data: string}) => void) };
  const invoke = vi.fn().mockResolvedValue("http://192.168.1.10");
  const shell = { location: { origin }, cloudNotesNetwork: network, __TAURI_INTERNALS__: { invoke } };
  vi.stubGlobal("window", Object.assign(shell, { top: shell }));
  return { network, invoke };
}

describe("Android 17 local network permission", () => {
  afterEach(() => vi.unstubAllGlobals());
  it("recognizes private IPv4, IPv6, VPN and local HTTPS addresses only", () => {
    for (const address of ["http://192.168.1.10:18080", "http://10.0.0.1", "https://172.31.255.1",
      "https://nas.local", "http://100.64.0.1", "http://[fd00::1]"]) expect(localServer(address)).toBe(true);
    for (const address of ["http://127.0.0.1", "https://notes.example.org", "http://192.168.1.10.invalid",
      "http://172.32.0.1", "https://192.168.0.1/test", "http://name@10.1.2.3", "bad"]) {
      expect(localServer(address)).toBe(false);
    }
  });
  it("waits before contacting the NAS and sends no server details to Android", async () => {
    const { network, invoke } = android();
    const opening = connect("http://192.168.1.10", false);
    expect(network.postMessage).toHaveBeenCalledWith("request");
    expect(invoke).not.toHaveBeenCalled();
    network.onmessage!({ data: "granted" });
    await opening;
    expect(invoke).toHaveBeenCalledOnce();
    expect(network.onmessage).toBeNull();
  });
  it("blocks requests when permission is denied and allows a later retry", async () => {
    const { network, invoke } = android("https://tauri.localhost");
    const opening = connect("http://192.168.1.10", true);
    network.onmessage!({ data: "denied" });
    await expect(opening).rejects.toThrow("本地网络权限");
    expect(invoke).not.toHaveBeenCalled();
    const retry = requestAndroidNetwork("http://192.168.1.10");
    network.onmessage!({ data: "granted" });
    await retry;
    expect(network.postMessage).toHaveBeenCalledTimes(2);
  });
  it("does not prompt on a public server, foreign origin, subframe or legacy device", async () => {
    const { network } = android();
    await requestAndroidNetwork("https://notes.example.org");
    Object.assign(window, { top: {} });
    await requestAndroidNetwork("http://10.0.0.1");
    expect(network.postMessage).not.toHaveBeenCalled();
    const foreign = android("https://other.example.org");
    await requestAndroidNetwork("http://10.0.0.1");
    expect(foreign.network.postMessage).not.toHaveBeenCalled();
    vi.stubGlobal("window", {});
    await requestAndroidNetwork("http://10.0.0.1");
  });
});
