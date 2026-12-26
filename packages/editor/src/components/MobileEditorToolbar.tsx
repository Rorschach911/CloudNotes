import React, { useRef, useState } from "react";
import type { Editor } from "@tiptap/react";
import type { EditorUploadResult } from "@cloudnotes/shared-types";
import {
  ArrowDown,
  ArrowUp,
  CheckSquare,
  Heading1,
  Heading2,
  Image as ImageIcon,
  Paperclip,
  FileVideo,
  IndentDecrease,
  IndentIncrease,
  KeyboardOff,
  Link2,
  List,
  MoreHorizontal,
  Redo2,
  Table2,
  Trash2,
  Undo2,
} from "lucide-react";
import { uploadedMediaNode } from "../utils/media";
import { ulid } from "ulid";
import { createEmptyTableData, tableDataToTiptapNode } from "../utils/tableClipboard";

export interface MobileEditorToolbarProps {
  editor: Editor | null;
  onUploadFile?: (file: File) => Promise<EditorUploadResult | null>;
  onDismissKeyboard?: () => void;
  className?: string;
}

/**
 * Mobile Keyboard Accessory Bar designed to sit directly above the Android/iOS soft keyboard.
 * Supports Undo/Redo, Indent/Outdent, H1/H2/List/Todo, Enhanced Table, Image, `[[` Link, Block Actions, and Dismiss Keyboard.
 */
export function MobileEditorToolbar({
  editor,
  onUploadFile,
  onDismissKeyboard,
  className = "",
}: MobileEditorToolbarProps) {
  const [actionsOpen, setActionsOpen] = useState(false);
  const imageInputRef = useRef<HTMLInputElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  if (!editor || !editor.isEditable) return null;

  const handlePick = async (e: React.ChangeEvent<HTMLInputElement>, asAttachment: boolean) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file || !onUploadFile) return;
    const result = await onUploadFile(file);
    if (result && !editor.isDestroyed && editor.isEditable) {
      editor.chain().focus().insertContent(uploadedMediaNode(result, asAttachment)).run();
    }
  };

  const handleIndent = () => {
    if (editor.isActive("taskItem")) {
      editor.chain().focus().sinkListItem("taskItem").run();
    } else if (editor.isActive("listItem")) {
      editor.chain().focus().sinkListItem("listItem").run();
    }
  };

  const handleOutdent = () => {
    if (editor.isActive("taskItem")) {
      editor.chain().focus().liftListItem("taskItem").run();
    } else if (editor.isActive("listItem")) {
      editor.chain().focus().liftListItem("listItem").run();
    }
  };

  const handleDeleteCurrentBlock = () => {
    const { $from } = editor.state.selection;
    if ($from.depth >= 1) {
      const start = $from.before(1);
      const end = $from.after(1);
      editor.view.dispatch(editor.state.tr.delete(start, end));
    }
    setActionsOpen(false);
  };

  return (
    <div
      className={`cn-mobile-toolbar ${className}`.trim()}
      onMouseDown={(e) => e.preventDefault()}
    >
      <input ref={imageInputRef} type="file" accept="image/*" hidden
        onChange={(e) => void handlePick(e, false)} />
      <input ref={fileInputRef} type="file" hidden
        onChange={(e) => void handlePick(e, true)} />

      {actionsOpen && (
        <div className="cn-mobile-actions-sheet">
          <button
            type="button"
            className="cn-mobile-action-pill"
            onClick={() => {
              editor.commands.moveCurrentBlockUp();
              setActionsOpen(false);
            }}
          >
            <ArrowUp size={14} /> 上移块
          </button>
          <button
            type="button"
            className="cn-mobile-action-pill"
            onClick={() => {
              editor.commands.moveCurrentBlockDown();
              setActionsOpen(false);
            }}
          >
            <ArrowDown size={14} /> 下移块
          </button>
          <button
            type="button"
            className="cn-mobile-action-pill cn-mobile-action-pill--danger"
            onClick={handleDeleteCurrentBlock}
          >
            <Trash2 size={14} /> 删除块
          </button>
        </div>
      )}

      <div className="cn-mobile-toolbar-scroll">
        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="撤销"
          disabled={!editor.can().undo()}
          onClick={() => editor.chain().focus().undo().run()}
        >
          <Undo2 size={16} />
        </button>
        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="重做"
          disabled={!editor.can().redo()}
          onClick={() => editor.chain().focus().redo().run()}
        >
          <Redo2 size={16} />
        </button>

        <span className="cn-mobile-tool-sep" />

        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="增加缩进"
          onClick={handleIndent}
        >
          <IndentIncrease size={16} />
        </button>
        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="减少缩进"
          onClick={handleOutdent}
        >
          <IndentDecrease size={16} />
        </button>

        <span className="cn-mobile-tool-sep" />

        <button
          type="button"
          className={`cn-mobile-tool-btn ${editor.isActive("heading", { level: 1 }) ? "cn-mobile-tool-btn--active" : ""}`}
          aria-label="一级标题"
          onClick={() => editor.chain().focus().toggleHeading({ level: 1 }).run()}
        >
          <Heading1 size={16} />
        </button>
        <button
          type="button"
          className={`cn-mobile-tool-btn ${editor.isActive("heading", { level: 2 }) ? "cn-mobile-tool-btn--active" : ""}`}
          aria-label="二级标题"
          onClick={() => editor.chain().focus().toggleHeading({ level: 2 }).run()}
        >
          <Heading2 size={16} />
        </button>
        <button
          type="button"
          className={`cn-mobile-tool-btn ${editor.isActive("bulletList") ? "cn-mobile-tool-btn--active" : ""}`}
          aria-label="无序列表"
          onClick={() => editor.chain().focus().toggleBulletList().run()}
        >
          <List size={16} />
        </button>
        <button
          type="button"
          className={`cn-mobile-tool-btn ${editor.isActive("taskList") ? "cn-mobile-tool-btn--active" : ""}`}
          aria-label="待办清单"
          onClick={() => editor.chain().focus().toggleTaskList().run()}
        >
          <CheckSquare size={16} />
        </button>

        <span className="cn-mobile-tool-sep" />

        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="插入增强表格"
          onClick={() => {
            editor
              .chain()
              .focus()
              .insertContent(tableDataToTiptapNode(createEmptyTableData(3, 3)))
              .run();
          }}
        >
          <Table2 size={16} />
        </button>
        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="插入图片"
          disabled={!onUploadFile}
          onClick={() => imageInputRef.current?.click()}
        >
          <ImageIcon size={16} />
        </button>
        <button type="button" className="cn-mobile-tool-btn" aria-label="上传文件附件"
          disabled={!onUploadFile} onClick={() => fileInputRef.current?.click()}>
          <Paperclip size={16} />
        </button>
        <button type="button" className="cn-mobile-tool-btn" aria-label="插入视频链接"
          onClick={() => editor.chain().focus().insertContent({
            type: "videoBlock", attrs: { blockId: ulid(), src: "" },
          }).run()}>
          <FileVideo size={16} />
        </button>
        <button
          type="button"
          className="cn-mobile-tool-btn"
          aria-label="插入页面双链 [["
          onClick={() => editor.chain().focus().insertContent("[[").run()}
        >
          <Link2 size={16} />
        </button>

        <button
          type="button"
          className={`cn-mobile-tool-btn ${actionsOpen ? "cn-mobile-tool-btn--active" : ""}`}
          aria-label="块操作"
          onClick={() => setActionsOpen((v) => !v)}
        >
          <MoreHorizontal size={16} />
        </button>
      </div>

      <button
        type="button"
        className="cn-mobile-tool-btn cn-mobile-dismiss-btn"
        aria-label="收起键盘"
        onClick={() => {
          editor.commands.blur();
          onDismissKeyboard?.();
        }}
      >
        <KeyboardOff size={16} />
      </button>
    </div>
  );
}
