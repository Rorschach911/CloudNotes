import { invoke } from "@tauri-apps/api/core";
import { nativeShell } from "./connection";

export function parseClip(raw: string): string {
  let data;
  try {
    data = JSON.parse(raw);
  } catch { throw new Error("无法读取剪藏文件。"); }
  if (data?.format !== "cloudnotes.clip.v1" ||
      typeof data.title !== "string" || data.title.length > 512 ||
      typeof data.url !== "string" || data.url.length > 4096 ||
      typeof data.text !== "string" || !data.text.trim() || data.text.length > 100000 ||
      typeof data.capturedAt !== "string" || !Number.isFinite(Date.parse(data.capturedAt))) {
    throw new Error("剪藏文件格式不正确或正文超过 10 万字。");
  }
  let source;
  try { source = new URL(data.url); } catch { throw new Error("剪藏来源网址无效。"); }
  if (!["http:", "https:"].includes(source.protocol) || source.username || source.password) {
    throw new Error("仅支持不含登录凭据的网页地址。");
  }
  return [data.title.replace(/[\r\n]+/g, " ").trim(), data.text.trim(),
    "来源 " + source.href + "\n剪藏于 " + new Date(data.capturedAt).toLocaleString("zh-CN")].filter(Boolean).join("\n\n");
}

export async function readClip(file: File) {
  if (file.size > 1024 * 1024) throw new Error("剪藏文件不能超过 1 MiB。");
  return parseClip(await file.text());
}

interface TextDetector {
  detect(image: ImageBitmap): Promise<{ rawValue: string }[]>;
}
interface DetectorHost {
  TextDetector?: new () => TextDetector;
}
const detector = () => (globalThis as DetectorHost).TextDetector;
export const nativeOcr = () => nativeShell() && /Windows/i.test(navigator.userAgent);
export const supportsOcr = () => nativeOcr() || Boolean(detector());

export function grayscale(data: Uint8ClampedArray) {
  const bytes = new Uint8Array(data.length / 4);
  for (let i = 0; i < bytes.length; i++) {
    const p = i * 4;
    bytes[i] = Math.round((299 * data[p] + 587 * data[p + 1] + 114 * data[p + 2]) / 1000);
  }
  return bytes;
}

function base64(bytes: Uint8Array) {
  const chunks: string[] = [];
  for (let i = 0; i < bytes.length; i += 16384) chunks.push(String.fromCharCode(...bytes.subarray(i, i + 16384)));
  return btoa(chunks.join(""));
}

/** No web RPC. The preview is inserted into a textarea for user review. */
export async function recognizeImage(file: File, language: string) {
  if (!/^image\/(png|jpeg|webp|bmp)$/i.test(file.type) || file.size > 16 * 1024 * 1024) {
    throw new Error("请选择 16 MiB 以内的 PNG、JPEG、WebP 或 BMP 图片。");
  }
  const image = await createImageBitmap(file);
  try {
    let text: string;
    const Detector = detector();
    if (nativeOcr()) {
      const canvas = document.createElement("canvas");
      const scale = Math.min(1, 3072 / Math.max(image.width, image.height));
      const width = canvas.width = Math.max(4, Math.ceil(image.width * scale / 4) * 4);
      const height = canvas.height = Math.max(1, Math.round(image.height * scale));
      const context = canvas.getContext("2d");
      if (!context) throw new Error("无法处理图片。");
      context.fillStyle = "#fff";
      context.fillRect(0, 0, width, height);
      context.drawImage(image, 0, 0, width, height);
      const gray = grayscale(context.getImageData(0, 0, width, height).data);
      canvas.width = canvas.height = 0;
      text = await invoke<string>("recognize_local_image", {
        width, height, language, grayBase64: base64(gray),
      });
    } else if (Detector) {
      const lines = await new Detector().detect(image);
      text = lines.map(line => line.rawValue).join("\n");
    } else {
      throw new Error("请使用 Windows 客户端或支持本地文字识别的浏览器。");
    }
    if (!text.trim()) throw new Error("未识别到文字，请尝试更清晰的图片。");
    return text.trim();
  } finally {
    image.close();
  }
}
