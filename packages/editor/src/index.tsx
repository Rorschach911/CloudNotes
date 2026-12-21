import type { BlockMutation, BlockRecord, PageNode } from "@cloudnotes/shared-types";

export interface BlockEditorProps {
  workspaceId: string;
  pageId: string;
  blocks: BlockRecord[];
  pages?: PageNode[];
  readOnly?: boolean;
  isMobile?: boolean;
  onMutations: (mutations: BlockMutation[]) => Promise<void> | void;
  onNavigatePage?: (pageId: string, blockId?: string) => void;
  onCreateLinkedPage?: (title: string) => Promise<string | null>;
  onUploadFile?: (file: File) => Promise<{ attachmentId: string; blobUri: string; originalName: string; mimeType: string } | null>;
}

export function BlockEditor(props: BlockEditorProps) {
  return (
    <div className="cn-editor-placeholder" data-page-id={props.pageId}>
      <p style={{ color: "var(--cn-text-muted)" }}>
        CloudNotes Block Editor ready ({props.blocks.length} blocks)
      </p>
    </div>
  );
}
