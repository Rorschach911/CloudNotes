import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Editor } from "@tiptap/react";
import type { PageNode } from "@cloudnotes/shared-types";
import { CornerDownRight, FilePlus2 } from "lucide-react";
import { extractPlainText } from "../codec/blockCodec";
import { scoreChinesePinyinMatch } from "../utils/pinyin";

export interface LinkTriggerState {
  mode: "pageLink" | "blockRef";
  query: string;
  range: { from: number; to: number };
  coords: { top: number; left: number };
}

export interface BlockCandidate {
  pageId: string;
  pageTitle: string;
  blockId: string;
  text: string;
}

export interface LinkAutocompletePopupProps {
  editor: Editor;
  pageId: string;
  pages: PageNode[];
  trigger: LinkTriggerState | null;
  onCreateLinkedPage?: (title: string) => Promise<string | null>;
  onSearchBlocks?: (query: string) => Promise<BlockCandidate[]>;
  onClose: () => void;
}

export function LinkAutocompletePopup({
  editor,
  pageId,
  pages,
  trigger,
  onCreateLinkedPage,
  onSearchBlocks,
  onClose,
}: LinkAutocompletePopupProps) {
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [remoteBlocks, setRemoteBlocks] = useState<BlockCandidate[]>([]);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setSelectedIndex(0);
  }, [trigger?.query, trigger?.mode]);

  useEffect(() => {
    if (!trigger || trigger.mode !== "blockRef" || !onSearchBlocks) {
      setRemoteBlocks([]);
      return;
    }
    let cancelled = false;
    void onSearchBlocks(trigger.query).then((res) => {
      if (!cancelled) setRemoteBlocks(res);
    });
    return () => {
      cancelled = true;
    };
  }, [trigger?.mode, trigger?.query, onSearchBlocks]);

  const pageMatches = useMemo(() => {
    if (!trigger || trigger.mode !== "pageLink") return [];
    const activePages = pages.filter((p) => !p.is_deleted);
    if (!trigger.query.trim()) return activePages.slice(0, 12);

    return activePages
      .map((page) => ({
        page,
        score: scoreChinesePinyinMatch(page.title, trigger.query),
      }))
      .filter((x) => x.score > 0)
      .sort((a, b) => b.score - a.score)
      .slice(0, 12)
      .map((x) => x.page);
  }, [trigger, pages]);

  const localBlockCandidates = useMemo((): BlockCandidate[] => {
    if (!trigger || trigger.mode !== "blockRef") return [];
    const currentPage = pages.find((p) => p.id === pageId);
    const pageTitle = currentPage?.title || "当前页面";
    const list: BlockCandidate[] = [];

    editor.state.doc.descendants((node) => {
      const bid = node.attrs?.blockId;
      if (typeof bid === "string" && bid && node.isBlock) {
        const text = extractPlainText(node.toJSON()).trim();
        if (text) {
          list.push({ pageId, pageTitle, blockId: bid, text });
        }
      }
    });

    const combined = [...list, ...remoteBlocks];
    const dedup = new Map<string, BlockCandidate>();
    for (const c of combined) {
      dedup.set(`${c.pageId}:${c.blockId}`, c);
    }

    const arr = Array.from(dedup.values());
    if (!trigger.query.trim()) return arr.slice(0, 12);
    return arr
      .map((c) => ({ c, score: scoreChinesePinyinMatch(c.text, trigger.query) }))
      .filter((x) => x.score > 0)
      .sort((a, b) => b.score - a.score)
      .slice(0, 12)
      .map((x) => x.c);
  }, [trigger, editor, pageId, pages, remoteBlocks]);

  const canCreatePage =
    trigger?.mode === "pageLink" &&
    Boolean(onCreateLinkedPage) &&
    trigger.query.trim().length > 0 &&
    !pageMatches.some((p) => p.title.toLowerCase() === trigger.query.trim().toLowerCase());

  const totalOptions =
    trigger?.mode === "pageLink"
      ? pageMatches.length + (canCreatePage ? 1 : 0)
      : localBlockCandidates.length;

  const insertPageLink = (targetPageId: string, label: string) => {
    if (!trigger) return;
    editor
      .chain()
      .focus()
      .deleteRange(trigger.range)
      .insertContent([
        { type: "pageLink", attrs: { targetPageId, label } },
        { type: "text", text: " " },
      ])
      .run();
    onClose();
  };

  const handleCreateNewPage = async () => {
    if (!trigger || !onCreateLinkedPage) return;
    const title = trigger.query.trim();
    if (!title) return;
    const newId = await onCreateLinkedPage(title);
    if (newId) {
      insertPageLink(newId, title);
    } else {
      onClose();
    }
  };

  const insertBlockRef = (candidate: BlockCandidate) => {
    if (!trigger) return;
    editor
      .chain()
      .focus()
      .deleteRange(trigger.range)
      .insertContent([
        {
          type: "blockRef",
          attrs: {
            targetPageId: candidate.pageId,
            targetBlockId: candidate.blockId,
            label: candidate.text.slice(0, 32),
          },
        },
        { type: "text", text: " " },
      ])
      .run();
    onClose();
  };

  useEffect(() => {
    if (!trigger) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedIndex((prev) => (totalOptions > 0 ? (prev + 1) % totalOptions : 0));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedIndex((prev) =>
          totalOptions > 0 ? (prev - 1 + totalOptions) % totalOptions : 0,
        );
      } else if (e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        if (trigger.mode === "pageLink") {
          if (selectedIndex < pageMatches.length) {
            const p = pageMatches[selectedIndex];
            insertPageLink(p.id, p.title);
          } else if (canCreatePage) {
            void handleCreateNewPage();
          }
        } else {
          const b = localBlockCandidates[selectedIndex];
          if (b) insertBlockRef(b);
        }
      } else if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };

    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [trigger, selectedIndex, totalOptions, pageMatches, localBlockCandidates, canCreatePage]);

  useEffect(() => {
    if (!trigger) return;
    const handleOutsideMouseDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    document.addEventListener("mousedown", handleOutsideMouseDown, true);
    return () => document.removeEventListener("mousedown", handleOutsideMouseDown, true);
  }, [trigger, onClose]);

  if (!trigger) return null;

  return (
    <div
      ref={menuRef}
      className="cn-link-popup"
      style={{ top: trigger.coords.top, left: trigger.coords.left }}
      onMouseDown={(e) => e.preventDefault()}
    >
      <div className="cn-slash-menu-header">
        <span>{trigger.mode === "pageLink" ? "页面双链 [[" : "块级引用 (("}</span>
        <span className="cn-slash-menu-hint">支持中文与拼音搜索</span>
      </div>

      <div className="cn-slash-menu-list">
        {trigger.mode === "pageLink" ? (
          <>
            {pageMatches.map((page, idx) => (
              <button
                key={page.id}
                type="button"
                className={`cn-slash-menu-item ${idx === selectedIndex ? "cn-slash-menu-item--active" : ""}`}
                onMouseEnter={() => setSelectedIndex(idx)}
                onClick={() => insertPageLink(page.id, page.title)}
              >
                <span className="cn-slash-item-icon">{page.icon || "📄"}</span>
                <span className="cn-slash-item-label">{page.title}</span>
              </button>
            ))}

            {canCreatePage && (
              <button
                type="button"
                className={`cn-slash-menu-item ${selectedIndex === pageMatches.length ? "cn-slash-menu-item--active" : ""}`}
                onMouseEnter={() => setSelectedIndex(pageMatches.length)}
                onClick={() => void handleCreateNewPage()}
              >
                <span className="cn-slash-item-icon">
                  <FilePlus2 size={15} />
                </span>
                <span className="cn-slash-item-label">
                  按 Enter 创建新页面「{trigger.query.trim()}」
                </span>
              </button>
            )}

            {pageMatches.length === 0 && !canCreatePage && (
              <div className="cn-slash-menu-empty">无匹配页面</div>
            )}
          </>
        ) : localBlockCandidates.length === 0 ? (
          <div className="cn-slash-menu-empty">无匹配内容块</div>
        ) : (
          localBlockCandidates.map((cand, idx) => (
            <button
              key={`${cand.pageId}:${cand.blockId}`}
              type="button"
              className={`cn-slash-menu-item ${idx === selectedIndex ? "cn-slash-menu-item--active" : ""}`}
              onMouseEnter={() => setSelectedIndex(idx)}
              onClick={() => insertBlockRef(cand)}
            >
              <span className="cn-slash-item-icon">
                <CornerDownRight size={14} />
              </span>
              <span className="cn-slash-item-text">
                <span className="cn-slash-item-label">{cand.text.slice(0, 46)}</span>
                <span className="cn-slash-item-desc">{cand.pageTitle}</span>
              </span>
            </button>
          ))
        )}
      </div>
    </div>
  );
}
