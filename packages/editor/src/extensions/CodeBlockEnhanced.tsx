import React, { useState } from "react";
import CodeBlockLowlight from "@tiptap/extension-code-block-lowlight";
import {
  NodeViewContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  type NodeViewProps,
} from "@tiptap/react";
import { common, createLowlight } from "lowlight";
import { Check, Copy, WrapText } from "lucide-react";

export const editorLowlight = createLowlight(common);

const CODE_LANGUAGES = [
  { value: "plaintext", label: "Plain Text" },
  { value: "typescript", label: "TypeScript" },
  { value: "javascript", label: "JavaScript" },
  { value: "rust", label: "Rust" },
  { value: "python", label: "Python" },
  { value: "go", label: "Go" },
  { value: "java", label: "Java" },
  { value: "c", label: "C" },
  { value: "cpp", label: "C++" },
  { value: "csharp", label: "C#" },
  { value: "sql", label: "SQL" },
  { value: "json", label: "JSON" },
  { value: "yaml", label: "YAML" },
  { value: "bash", label: "Bash / Shell" },
  { value: "html", label: "HTML / XML" },
  { value: "css", label: "CSS" },
  { value: "markdown", label: "Markdown" },
];

function CodeBlockView({ node, updateAttributes, editor }: NodeViewProps) {
  const [copied, setCopied] = useState(false);
  const language = String(node.attrs.language || "plaintext");
  const wrapLines = Boolean(node.attrs.wrapLines);
  const caption = String(node.attrs.caption || "");

  const handleCopy = async () => {
    const code = node.textContent ?? "";
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore clipboard failures in restricted webviews
    }
  };

  return (
    <NodeViewWrapper
      className={`cn-code-block ${wrapLines ? "cn-code-block--wrap" : ""}`}
      data-block-id={node.attrs.blockId}
    >
      <div className="cn-code-block-toolbar" contentEditable={false}>
        <select
          aria-label="代码语言"
          className="cn-code-lang-select"
          value={language}
          disabled={!editor.isEditable}
          onChange={(e) => updateAttributes({ language: e.target.value })}
        >
          {CODE_LANGUAGES.map((lang) => (
            <option key={lang.value} value={lang.value}>
              {lang.label}
            </option>
          ))}
        </select>

        <div className="cn-code-toolbar-actions">
          <button
            type="button"
            className={`cn-code-action-btn ${wrapLines ? "cn-code-action-btn--active" : ""}`}
            title={wrapLines ? "取消自动换行" : "自动换行"}
            onClick={() => updateAttributes({ wrapLines: !wrapLines })}
          >
            <WrapText size={13} />
            <span>换行</span>
          </button>
          <button
            type="button"
            className="cn-code-action-btn"
            title="一键复制代码"
            onClick={() => void handleCopy()}
          >
            {copied ? <Check size={13} /> : <Copy size={13} />}
            <span>{copied ? "已复制" : "复制"}</span>
          </button>
        </div>
      </div>

      <pre className="cn-code-pre">
        <NodeViewContent as="code" />
      </pre>

      {(caption || editor.isEditable) && (
        <div className="cn-code-caption-wrap" contentEditable={false}>
          <input
            type="text"
            className="cn-block-caption-input"
            value={caption}
            readOnly={!editor.isEditable}
            placeholder="添加代码说明..."
            onChange={(e) => updateAttributes({ caption: e.target.value })}
          />
        </div>
      )}
    </NodeViewWrapper>
  );
}

export const CodeBlockEnhanced = CodeBlockLowlight.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      language: {
        default: "plaintext",
      },
      wrapLines: {
        default: false,
        parseHTML: (el) => el.getAttribute("data-wrap-lines") === "true",
        renderHTML: (attrs) => (attrs.wrapLines ? { "data-wrap-lines": "true" } : {}),
      },
      caption: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-caption") || "",
        renderHTML: (attrs) => (attrs.caption ? { "data-caption": attrs.caption } : {}),
      },
    };
  },

  addNodeView() {
    return ReactNodeViewRenderer(CodeBlockView);
  },
}).configure({
  lowlight: editorLowlight,
  defaultLanguage: "plaintext",
});
