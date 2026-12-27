import { capturePage, makeClip } from "./capture.mjs";
const byId = id => document.getElementById(id);
const status = byId("status");
const mode = byId("mode");
const body = byId("body");
const title = byId("title");
const url = byId("source");

async function initialize() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  const [response] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: capturePage });
  const data = response.result;
  if (!data) throw new Error();
  title.value = data.title;
  url.value = data.url;
  mode.value = data.selection ? "selection" : "article";
  mode.options[0].disabled = !data.selection;
  const update = () => {
    body.value = data[mode.value];
    status.textContent = data.truncated[mode.value] ? "内容过长，仅保留前 10 万字，请检查预览。" : "已移除网址参数和片段，可在导出前编辑。";
  };
  mode.onchange = update;
  body.oninput = () => { data[mode.value] = body.value; };
  update();
  byId("download").disabled = byId("copy").disabled = false;
}

byId("copy").onclick = async () => {
  try {
    const clip = makeClip(title.value, url.value, body.value);
    await navigator.clipboard.writeText([clip.title, clip.url, clip.text].join("\n\n"));
    status.textContent = "已复制，打开 CloudNotes 速记即可粘贴。";
  } catch { status.textContent = "复制失败，请检查内容或下载剪藏文件。"; }
};
byId("download").onclick = () => {
  try {
    const clip = makeClip(title.value, url.value, body.value);
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([JSON.stringify(clip)], { type: "application/json" }));
    link.download = "cloudnotes-" + Date.now() + ".cnclip";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    status.textContent = "请在 CloudNotes 速记中选择“导入剪藏”。";
  } catch { status.textContent = "请检查网址和剪藏内容。"; }
};
void initialize().catch(() => {
  status.textContent = "无法读取此页面。请在普通网页中点击扩展图标。";
});
