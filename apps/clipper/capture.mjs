// This function is serialized by chrome.scripting and runs in an isolated world.
// Do not access form values, page scripts, storage or third-party frames.
export function capturePage() {
  const skipped = 'script,style,noscript,template,nav,aside,footer,form,button,input,textarea,select,iframe,svg,canvas,[hidden],[inert],[aria-hidden="true"],[role="navigation"],[role="dialog"],[contenteditable]:not([contenteditable="false"])';
  const visible = element => {
    if (!element || element.closest(skipped)) return false;
    if (element.checkVisibility) return element.checkVisibility({ visibilityProperty: true, opacityProperty: true });
    return element.getClientRects().length > 0 && getComputedStyle(element).visibility === 'visible';
  };
  const source = new URL(location.href);
  if (!["http:", "https:"].includes(source.protocol)) throw new Error("仅支持普通网页");
  source.username = source.password = source.search = source.hash = "";
  const selection = window.getSelection();
  const selected = selection && !selection.isCollapsed && visible(selection.anchorNode?.parentElement)
    && visible(selection.focusNode?.parentElement) ? selection.toString().trim() : "";
  const candidates = Array.from(document.querySelectorAll("article,main,[role=main]")).filter(visible);
  const root = candidates.sort((a, b) => (b.textContent?.length || 0) - (a.textContent?.length || 0))[0] || document.body;
  const pieces = [];
  let previous = null;
  let length = 0;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node; (node = walker.nextNode()) && length <= 100000;) {
    const parent = node.parentElement;
    if (!node.nodeValue?.trim() || !visible(parent)) continue;
    const block = parent.closest("p,li,h1,h2,h3,h4,h5,h6,pre,blockquote,figcaption,div,section,tr");
    const text = parent.closest("pre") ? node.nodeValue : node.nodeValue.replace(/\s+/g, " ");
    if (pieces.length && block !== previous) pieces.push("\n\n");
    pieces.push(text);
    length += text.length;
    previous = block;
  }
  const article = pieces.join("").trim();
  return {
    title: document.title.trim().slice(0, 512), url: source.href,
    selection: selected.slice(0, 100000), article: article.slice(0, 100000),
    truncated: { selection: selected.length > 100000, article: article.length > 100000 },
  };
}

export function makeClip(title, url, text, now = new Date()) {
  const source = new URL(url);
  if (!["https:", "http:"].includes(source.protocol) || source.username || source.password || url.length > 4096) {
    throw new Error("请检查来源网址");
  }
  if (!text.trim() || text.length > 100000) throw new Error("请检查剪藏内容");
  return {
    format: "cloudnotes.clip.v1", title: title.trim().slice(0, 512),
    url: source.href, text: text.trim(), capturedAt: now.toISOString(),
  };
}
