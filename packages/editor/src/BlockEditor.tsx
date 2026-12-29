import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import type {
  BlockMutation,
  BlockPreview,
  BlockRecord,
  EditorUploadResult,
  PageNode,
  PageProps,
  TocHeadingItem,
} from "@cloudnotes/shared-types";
import { EditorContent, useEditor, type Editor, type JSONContent } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import Color from "@tiptap/extension-color";
import Highlight from "@tiptap/extension-highlight";
import Link from "@tiptap/extension-link";
import Placeholder from "@tiptap/extension-placeholder";
import TaskItem from "@tiptap/extension-task-item";
import TaskList from "@tiptap/extension-task-list";
import TextAlign from "@tiptap/extension-text-align";
import TextStyle from "@tiptap/extension-text-style";
import Underline from "@tiptap/extension-underline";
import { ArrowLeft } from "lucide-react";
import type { EditorView } from "@tiptap/pm/view";
import { insertMediaFiles, pasteVideoLink } from "./utils/media";
import { runEditorAction, type EditorAction, type EditorShortcuts } from "./utils/editorActions";

import { blocksToTiptapDoc, extractTocHeadings, type BlockSnapshot } from "./codec/blockCodec";
import { documentCache } from "./codec/documentCache";
import { MutationFlushQueue, type EditorSaveState } from "./codec/mutationTracker";
import { EditorRuntimeContext } from "./context/EditorContext";
import { UniqueBlockId } from "./extensions/UniqueBlockId";
import { BlockAttributes } from "./extensions/BlockAttributes";
import { TaskScheduling } from "./extensions/TaskScheduling";
import { ToggleBlock } from "./extensions/ToggleBlock";
import { CalloutBlock } from "./extensions/CalloutBlock";
import { CodeBlockEnhanced } from "./extensions/CodeBlockEnhanced";
import { InlineMath, MathBlock } from "./extensions/MathExtensions";
import { MermaidBlock } from "./extensions/MermaidBlock";
import { Column, ColumnList } from "./extensions/ColumnLayout";
import {
  EnhancedTable,
  EnhancedTableCell,
  EnhancedTableHeader,
  EnhancedTableRow,
} from "./extensions/EnhancedTable";
import {
  AudioBlock,
  BookmarkBlock,
  DatabaseRefBlock,
  FileBlock,
  ImageBlock,
  PdfBlock,
  SubpageRefBlock,
  SyncedBlock,
  TocBlock,
  VideoBlock,
} from "./extensions/MediaBlocks";
import { BlockRefNode, PageLinkNode } from "./extensions/LinkNodes";
import {
  SlashCommandMenu,
  type SlashTriggerState,
} from "./components/SlashCommandMenu";
import {
  LinkAutocompletePopup,
  type BlockCandidate,
  type LinkTriggerState,
} from "./components/LinkAutocompletePopup";
import {
  EmojiAutocompletePopup,
  type EmojiTriggerState,
} from "./components/EmojiAutocompletePopup";
import { FloatingBubbleMenu } from "./components/FloatingBubbleMenu";
import { BlockHandle } from "./components/BlockHandle";
import { MobileEditorToolbar } from "./components/MobileEditorToolbar";

export interface BlockEditorHandle {
  /** Synchronously flushes any pending debounced mutations immediately (e.g., before tab switch or PIN lock). */
  flushNow: () => Promise<void>;
  /** Clear edits already persisted by explicit conflict resolution. */
  discardPending: () => void;
  /** Returns the underlying TipTap Editor instance. */
  getEditor: () => Editor | null;
  /** Returns current H1-H3 headings for the right-side TOC inspector. */
  getTocHeadings: () => TocHeadingItem[];
  /** Scrolls to and highlights a specific block by its ULID. */
  focusBlock: (blockId: string) => void;
}

export interface BlockEditorProps {
  workspaceId: string;
  pageId: string;
  blocks: BlockRecord[];
  pages?: PageNode[];
  pageProps?: Partial<PageProps>;
  readOnly?: boolean;
  isMobile?: boolean;
  /** Render the built-in toolbar when `isMobile` is true (default: true). */
  showMobileToolbar?: boolean;
  /** Optional host outside the scrolling document, e.g. above the app's bottom navigation. */
  mobileToolbarContainer?: HTMLElement | null;
  debounceMs?: number;
  shortcuts?: EditorShortcuts;
  onMutations: (mutations: BlockMutation[]) => Promise<void> | void;
  onDocumentChange?: (doc: JSONContent, baseline: ReadonlyMap<string, BlockSnapshot>, uncertain: ReadonlySet<string>) => void;
  onSaveStateChange?: (state: EditorSaveState) => void;
  shouldRetry?: (error: unknown) => boolean;
  onNavigatePage?: (pageId: string, blockId?: string) => void;
  onCreateLinkedPage?: (title: string) => Promise<string | null>;
  resolveMediaUrl?: (uri: string) => string;
  renderPdf?: (src: string) => React.ReactNode;
  onUploadFile?: (file: File) => Promise<EditorUploadResult | null>;
  onOpenAttachment?: (file: EditorUploadResult) => void;
  onFetchBlockPreview?: (targetPageId: string, targetBlockId: string) => Promise<BlockPreview | null>;
  onSearchBlocks?: (query: string) => Promise<BlockCandidate[]>;
  onOpenLightbox?: (src: string, caption?: string) => void;
  onCopyBlockLink?: (pageId: string, blockId: string) => void;
  onTocChange?: (headings: TocHeadingItem[]) => void;
  onEditorReady?: (editor: Editor | null) => void;
  renderDatabase?: (databaseId: string, viewId?: string | null) => React.ReactNode;
  onCreateInlineDatabase?: (title?: string) => Promise<{ databaseId: string; title: string } | null>;
}

function detectTriggers(editor: Editor): {
  slash: SlashTriggerState | null;
  link: LinkTriggerState | null;
  emoji: EmojiTriggerState | null;
} {
  const { selection } = editor.state;
  if (!selection.empty || !editor.isEditable || editor.isActive("codeBlock")) {
    return { slash: null, link: null, emoji: null };
  }

  const { $from } = selection;
  const textBefore = $from.parent.textBetween(0, $from.parentOffset, undefined, "\ufffc");

  const getCoords = () => {
    try {
      const c = editor.view.coordsAtPos($from.pos);
      return {
        top: Math.min(c.bottom + 6, Math.max(16, window.innerHeight - 350)),
        left: Math.min(c.left, Math.max(16, window.innerWidth - 344)),
      };
    } catch {
      return { top: 100, left: 100 };
    }
  };

  // 1. Check `[[` page link trigger
  const pageLinkMatch = textBefore.match(/\[\[([^\[\]\n]*)$/);
  if (pageLinkMatch) {
    const query = pageLinkMatch[1];
    return {
      slash: null,
      emoji: null,
      link: {
        mode: "pageLink",
        query,
        range: { from: $from.pos - pageLinkMatch[0].length, to: $from.pos },
        coords: getCoords(),
      },
    };
  }

  // 2. Check `((` block ref trigger
  const blockRefMatch = textBefore.match(/\(\(([^()\n]*)$/);
  if (blockRefMatch) {
    const query = blockRefMatch[1];
    return {
      slash: null,
      emoji: null,
      link: {
        mode: "blockRef",
        query,
        range: { from: $from.pos - blockRefMatch[0].length, to: $from.pos },
        coords: getCoords(),
      },
    };
  }

  // 3. Check `/` slash menu trigger (at start of block or after whitespace)
  const slashMatch = textBefore.match(/(?:^|\s)\/([^\s/]*)$/);
  if (slashMatch) {
    const query = slashMatch[1];
    const slashLength = query.length + 1;
    return {
      slash: {
        active: true,
        query,
        range: { from: $from.pos - slashLength, to: $from.pos },
        coords: getCoords(),
      },
      link: null,
      emoji: null,
    };
  }

  // 4. Check `:keyword` emoji trigger (at start of block or after whitespace, 1+ chars)
  const emojiMatch = textBefore.match(/(?:^|\s):([^\s:]{1,20})$/);
  if (emojiMatch) {
    const query = emojiMatch[1];
    const tokenLen = query.length + 1;
    return {
      slash: null,
      link: null,
      emoji: {
        active: true,
        query,
        range: { from: $from.pos - tokenLen, to: $from.pos },
        coords: getCoords(),
      },
    };
  }

  return { slash: null, link: null, emoji: null };
}

// Keep the editor, its undo history, callbacks and queue bound to one document.
export const BlockEditor = forwardRef<BlockEditorHandle, BlockEditorProps>(function BlockEditor(props, ref) {
  return <PageEditor key={`${props.workspaceId}:${props.pageId}`} {...props} ref={ref} />;
});

const PageEditor = forwardRef<BlockEditorHandle, BlockEditorProps>(function PageEditor(
  {
    workspaceId,
    pageId,
    blocks,
    pages = [],
    pageProps,
    readOnly = false,
    isMobile = false,
    showMobileToolbar = true,
    mobileToolbarContainer,
    debounceMs = 300,
    shortcuts,
    onMutations,
    onDocumentChange,
    onSaveStateChange,
    shouldRetry,
    onNavigatePage,
    onCreateLinkedPage,
    resolveMediaUrl,
    renderPdf,
    onUploadFile,
    onOpenAttachment,
    onFetchBlockPreview,
    onSearchBlocks,
    onOpenLightbox,
    onCopyBlockLink,
    onTocChange,
    onEditorReady,
    renderDatabase,
    onCreateInlineDatabase,
  },
  ref,
) {
  const canvasRef = useRef<HTMLDivElement>(null);
  const [slashTrigger, setSlashTrigger] = useState<SlashTriggerState | null>(null);
  const [linkTrigger, setLinkTrigger] = useState<LinkTriggerState | null>(null);
  const [emojiTrigger, setEmojiTrigger] = useState<EmojiTriggerState | null>(null);
  const [zoomedBlockId, setZoomedBlockId] = useState<string | null>(null);
  const dismissedTriggerKeyRef = useRef<string | null>(null);

  const effectiveReadOnly = readOnly || Boolean(pageProps?.read_only_lock);

  const readDocument = useMemo(() => documentCache(), [pageId]);
  const initialDoc = useMemo(() => blocksToTiptapDoc(blocks), [pageId]);

  const callbacks = useRef({ onDocumentChange, onSaveStateChange, shouldRetry });
  callbacks.current = { onDocumentChange, onSaveStateChange, shouldRetry };
  const [queue] = useState(() => {
    const initial = new MutationFlushQueue(blocks, {
      debounceMs,
      onMutations,
      onSaveStateChange: (state) => callbacks.current.onSaveStateChange?.(state),
      shouldRetry: (err) => callbacks.current.shouldRetry?.(err) ?? true,
    });
    // Normalize optional attributes before diffing, so typing into one block
    // will not rewrite otherwise unchanged blocks with default attributes.
    if (blocks.length) initial.reset(blocks, initialDoc);
    return initial;
  });

  useEffect(() => {
    queue.setCallback(onMutations);
  }, [onMutations, queue]);

  const onUploadRef = useRef(onUploadFile);
  onUploadRef.current = onUploadFile;

  function insertFiles(view: EditorView, files?: FileList, pos?: number) {
    const upload = onUploadRef.current;
    if (!view.editable || !files?.length || !upload) return false;
    // Clipboard and drag data are only accessible synchronously within the event.
    void insertMediaFiles(view, Array.from(files), upload, pos);
    return true;
  }

  const onTocChangeRef = useRef(onTocChange);
  onTocChangeRef.current = onTocChange;

  const editor = useEditor(
    {
      extensions: [
        StarterKit.configure({
          heading: { levels: [1, 2, 3] },
          codeBlock: false,
        }),
        UniqueBlockId,
        BlockAttributes,
        Underline,
        TextStyle,
        Color,
        Highlight.configure({ multicolor: true }),
        TextAlign.configure({ types: ["heading", "paragraph"] }),
        Link.configure({
          openOnClick: false,
          autolink: true,
          HTMLAttributes: { rel: "noopener noreferrer", target: "_blank" },
        }),
        Placeholder.configure({
          placeholder: ({ node }) => {
            if (node.type.name === "heading") {
              return `标题 ${node.attrs.level}`;
            }
            return "输入内容，按 / 唤起块菜单，[[ 链接页面，(( 引用块...";
          },
        }),
        TaskList,
        TaskScheduling,
        TaskItem.configure({ nested: true }),
        ToggleBlock,
        CalloutBlock,
        CodeBlockEnhanced,
        MathBlock,
        InlineMath,
        MermaidBlock,
        ColumnList,
        Column,
        EnhancedTable,
        EnhancedTableRow,
        EnhancedTableHeader,
        EnhancedTableCell,
        ImageBlock,
        AudioBlock,
        VideoBlock,
        PdfBlock,
        FileBlock,
        BookmarkBlock,
        TocBlock,
        SyncedBlock,
        SubpageRefBlock,
        DatabaseRefBlock,
        PageLinkNode,
        BlockRefNode,
      ],
      content: initialDoc,
      editable: !effectiveReadOnly,
      editorProps: {
        handleDrop(view, event) {
          const pos = view.posAtCoords({ left: event.clientX, top: event.clientY })?.pos;
          return insertFiles(view, event.dataTransfer?.files, pos);
        },
        handlePaste(view, event) {
          if (insertFiles(view, event.clipboardData?.files)) return true;
          return pasteVideoLink(view, event.clipboardData?.getData("text/plain") ?? "");
        },
      },
      onUpdate({ editor: ed }) {
        const { doc: json, headings, changed } = readDocument(ed.state.doc);
        queue.schedule(json);
        callbacks.current.onDocumentChange?.(json, queue.acknowledgedBlocks(), queue.uncertainBlocks());
        if (changed) onTocChangeRef.current?.(headings);
        dismissedTriggerKeyRef.current = null;
        const { slash, link, emoji } = detectTriggers(ed);
        setSlashTrigger(slash);
        setLinkTrigger(link);
        setEmojiTrigger(emoji);
      },
      onSelectionUpdate({ editor: ed }) {
        const { slash, link, emoji } = detectTriggers(ed);
        const key = slash
          ? `slash:${slash.range.from}:${slash.range.to}`
          : link
            ? `link:${link.mode}:${link.range.from}:${link.range.to}`
            : emoji
              ? `emoji:${emoji.range.from}:${emoji.range.to}`
              : null;
        if (key && key === dismissedTriggerKeyRef.current) {
          setSlashTrigger(null);
          setLinkTrigger(null);
          setEmojiTrigger(null);
          return;
        }
        setSlashTrigger(slash);
        setLinkTrigger(link);
        setEmojiTrigger(emoji);
      },
    },
    [pageId],
  );

  // Notify parent when editor instance changes
  useEffect(() => {
    if (!editor || !shortcuts) return;
    const dom = editor.view.dom;
    const onKey = (e: KeyboardEvent) => {
      if (!e.altKey || !e.shiftKey || e.ctrlKey || e.metaKey || e.isComposing || !editor.isEditable) return;
      const action = (Object.keys(shortcuts) as EditorAction[]).find(key => e.code === "Key" + shortcuts[key]);
      if (action && runEditorAction(editor, action)) {
        e.preventDefault();
        e.stopPropagation();
      }
    };
    dom.addEventListener("keydown", onKey, true);
    return () => dom.removeEventListener("keydown", onKey, true);
  }, [editor, shortcuts]);

  useEffect(() => {
    onEditorReady?.(editor);
    if (editor) {
      onTocChangeRef.current?.(readDocument(editor.state.doc).headings);
    }
    return () => {
      onEditorReady?.(null);
    };
  }, [editor, onEditorReady, readDocument]);

  // Keep editable synced with readOnly / pageProps.read_only_lock
  useEffect(() => {
    if (editor && editor.isEditable === effectiveReadOnly) {
      editor.setEditable(!effectiveReadOnly, false);
    }
  }, [editor, effectiveReadOnly]);

  // Flush synchronously on visibilitychange, window blur, and component unmount (critical before PIN lock!)
  useEffect(() => {
    const flushPending = () => {
      if (queue.hasPending()) void queue.flushNow().catch(() => {});
    };
    const handleBeforeUnload = (event: BeforeUnloadEvent) => {
      if (!queue.hasPending()) return;
      flushPending();
      event.preventDefault();
      event.returnValue = true;
    };

    const handleVisibility = () => {
      if (document.visibilityState === "hidden") {
        flushPending();
      }
    };

    document.addEventListener("visibilitychange", handleVisibility);
    window.addEventListener("blur", flushPending);
    window.addEventListener("beforeunload", handleBeforeUnload);
    window.addEventListener("online", flushPending);
    window.addEventListener("pagehide", flushPending);
    return () => {
      document.removeEventListener("visibilitychange", handleVisibility);
      window.removeEventListener("blur", flushPending);
      window.removeEventListener("beforeunload", handleBeforeUnload);
      window.removeEventListener("online", flushPending);
      window.removeEventListener("pagehide", flushPending);
      flushPending();
      queue.dispose();
    };
  }, [queue]);

  // Apply Zoom-in Focus styling cleanly on DOM
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const pm = canvas.querySelector(".ProseMirror");
    if (!pm) return;
    Array.from(pm.children).forEach((child) => {
      const el = child as HTMLElement;
      if (!zoomedBlockId) {
        el.style.display = "";
      } else {
        const bid = el.getAttribute("data-block-id") || el.querySelector("[data-block-id]")?.getAttribute("data-block-id");
        el.style.display = bid === zoomedBlockId ? "" : "none";
      }
    });
  }, [zoomedBlockId, editor?.state.doc]);

  const flushNow = useCallback(() => queue.flushNow(), [queue]);

  const focusBlock = useCallback((blockId: string) => {
    const el = canvasRef.current?.querySelector(`[data-block-id="${blockId}"]`) as HTMLElement | null;
    if (!el) return;
    el.scrollIntoView({ behavior: "smooth", block: "center" });
    el.classList.remove("cn-block-flash");
    void el.offsetWidth;
    el.classList.add("cn-block-flash");
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      flushNow,
      discardPending: () => queue.discardPending(),
      getEditor: () => editor,
      getTocHeadings: () => (editor ? extractTocHeadings(editor.getJSON()) : []),
      focusBlock,
    }),
    [flushNow, editor, focusBlock, queue],
  );

  const handleConvertSelectionToPageLink = useCallback(
    async (selectedText: string) => {
      if (!editor) return;
      const existing = pages.find(
        (p) => !p.is_deleted && p.title.toLowerCase() === selectedText.toLowerCase(),
      );
      let targetId = existing?.id ?? null;
      if (!targetId && onCreateLinkedPage) {
        targetId = await onCreateLinkedPage(selectedText);
      }
      if (!targetId) return;

      editor
        .chain()
        .focus()
        .deleteSelection()
        .insertContent({
          type: "pageLink",
          attrs: { targetPageId: targetId, label: selectedText },
        })
        .run();
    },
    [editor, pages, onCreateLinkedPage],
  );

  const runtimeValue = useMemo(
    () => ({
      workspaceId,
      pageId,
      pages,
      readOnly: effectiveReadOnly,
      isMobile,
      onNavigatePage,
      onCreateLinkedPage,
      resolveMediaUrl,
      renderPdf,
      onUploadFile,
      onOpenAttachment,
      onFetchBlockPreview,
      onOpenLightbox,
      onCopyBlockLink,
      onZoomBlock: setZoomedBlockId,
      renderDatabase,
      onCreateInlineDatabase,
      zoomedBlockId,
    }),
    [
      workspaceId,
      pageId,
      pages,
      effectiveReadOnly,
      isMobile,
      onNavigatePage,
      onCreateLinkedPage,
      resolveMediaUrl,
      renderPdf,
      onUploadFile,
      onOpenAttachment,
      onFetchBlockPreview,
      onOpenLightbox,
      onCopyBlockLink,
      renderDatabase,
      onCreateInlineDatabase,
      zoomedBlockId,
    ],
  );

  const handleOpenEmojiPickerAtCursor = useCallback(() => {
    if (!editor) return;
    const { from } = editor.state.selection;
    let coords = { top: 140, left: 160 };
    try {
      const c = editor.view.coordsAtPos(from);
      coords = {
        top: Math.min(c.bottom + 6, Math.max(16, window.innerHeight - 350)),
        left: Math.min(c.left, Math.max(16, window.innerWidth - 320)),
      };
    } catch {
      // fallback coords
    }
    setEmojiTrigger({
      active: true,
      query: "",
      range: { from, to: from },
      coords,
    });
  }, [editor]);

  const fontClass =
    pageProps?.font_family === "serif"
      ? "cn-editor-shell--serif"
      : pageProps?.font_family === "mono"
        ? "cn-editor-shell--mono"
        : "";

  const shellClasses = [
    "cn-editor-shell",
    fontClass,
    pageProps?.full_width ? "cn-editor-shell--full-width" : "",
    pageProps?.small_text ? "cn-editor-shell--small" : "",
    isMobile ? "cn-editor-shell--mobile" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const mobileToolbar = isMobile && showMobileToolbar && !effectiveReadOnly
    ? <MobileEditorToolbar editor={editor} onUploadFile={onUploadFile} />
    : null;

  return (
    <EditorRuntimeContext.Provider value={runtimeValue}>
      <div className={shellClasses} data-page-id={pageId} data-workspace-id={workspaceId}>
        <div
          ref={canvasRef}
          className="cn-editor-canvas"
          data-zoom-block={zoomedBlockId ?? undefined}
        >
          {zoomedBlockId && (
            <div className="cn-zoom-banner">
              <span>当前处于块聚焦模式 (Zoom-in)</span>
              <button
                type="button"
                className="cn-code-action-btn"
                onClick={() => setZoomedBlockId(null)}
              >
                <ArrowLeft size={13} /> 返回完整页面
              </button>
            </div>
          )}

          <div className="cn-block-handle-host">
            {editor && !isMobile && !effectiveReadOnly && (
              <BlockHandle
                editor={editor}
                containerRef={canvasRef}
                pageId={pageId}
                onCopyBlockLink={onCopyBlockLink}
                onZoomBlock={setZoomedBlockId}
                actionContext={{
                  onCreateInlineDatabase,
                  onOpenEmojiPicker: handleOpenEmojiPickerAtCursor,
                }}
              />
            )}
          </div>

          {/* TipTap reparents the menu. Unmount its host when switching to read-only. */}
          {editor && !effectiveReadOnly && (
            <div className="cn-bubble-menu-host">
              <FloatingBubbleMenu
                editor={editor}
                onConvertSelectionToPageLink={handleConvertSelectionToPageLink}
              />
            </div>
          )}

          <EditorContent editor={editor} />

          <div className="cn-editor-popups-host">
            {editor && slashTrigger && (
              <SlashCommandMenu
                editor={editor}
                trigger={slashTrigger}
                onClose={() => {
                  dismissedTriggerKeyRef.current = `slash:${slashTrigger.range.from}:${slashTrigger.range.to}`;
                  setSlashTrigger(null);
                }}
                actionContext={{
                  onCreateInlineDatabase,
                  onOpenEmojiPicker: handleOpenEmojiPickerAtCursor,
                }}
              />
            )}

            {editor && linkTrigger && (
              <LinkAutocompletePopup
                editor={editor}
                pageId={pageId}
                pages={pages}
                trigger={linkTrigger}
                onCreateLinkedPage={onCreateLinkedPage}
                onSearchBlocks={onSearchBlocks}
                onClose={() => {
                  dismissedTriggerKeyRef.current = `link:${linkTrigger.mode}:${linkTrigger.range.from}:${linkTrigger.range.to}`;
                  setLinkTrigger(null);
                }}
              />
            )}

            {editor && emojiTrigger && (
              <EmojiAutocompletePopup
                editor={editor}
                trigger={emojiTrigger}
                onClose={() => {
                  dismissedTriggerKeyRef.current = `emoji:${emojiTrigger.range.from}:${emojiTrigger.range.to}`;
                  setEmojiTrigger(null);
                }}
              />
            )}
          </div>
        </div>

        {mobileToolbar && mobileToolbarContainer
          ? createPortal(mobileToolbar, mobileToolbarContainer)
          : mobileToolbar}
      </div>
    </EditorRuntimeContext.Provider>
  );
});
