import React, { createContext, useContext } from "react";
import type { BlockPreview, EditorUploadResult, PageNode } from "@cloudnotes/shared-types";

export interface EditorRuntimeContextValue {
  workspaceId: string;
  pageId: string;
  pages: PageNode[];
  readOnly: boolean;
  isMobile: boolean;
  onNavigatePage?: (pageId: string, blockId?: string) => void;
  onCreateLinkedPage?: (title: string) => Promise<string | null>;
  resolveMediaUrl?: (uri: string) => string;
  renderPdf?: (src: string) => React.ReactNode;
  onUploadFile?: (file: File) => Promise<EditorUploadResult | null>;
  onOpenAttachment?: (file: EditorUploadResult) => void;
  onFetchBlockPreview?: (targetPageId: string, targetBlockId: string) => Promise<BlockPreview | null>;
  onOpenLightbox?: (src: string, caption?: string) => void;
  onCopyBlockLink?: (pageId: string, blockId: string) => void;
  onZoomBlock?: (blockId: string | null) => void;
  renderDatabase?: (databaseId: string, viewId?: string | null) => React.ReactNode;
  onCreateInlineDatabase?: (title?: string) => Promise<{ databaseId: string; title: string } | null>;
  zoomedBlockId: string | null;
}

const defaultCtx: EditorRuntimeContextValue = {
  workspaceId: "",
  pageId: "",
  pages: [],
  readOnly: false,
  isMobile: false,
  zoomedBlockId: null,
};

export const EditorRuntimeContext = createContext<EditorRuntimeContextValue>(defaultCtx);

export function useEditorRuntime(): EditorRuntimeContextValue {
  return useContext(EditorRuntimeContext);
}
