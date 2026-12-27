import "katex/dist/katex.min.css";
import "./styles/editor.css";

export {
  BlockEditor,
  type BlockEditorProps,
  type BlockEditorHandle,
} from "./BlockEditor";

export {
  MobileEditorToolbar,
  type MobileEditorToolbarProps,
} from "./components/MobileEditorToolbar";

export {
  SLASH_MENU_ITEMS,
  filterSlashMenuItems,
  type SlashMenuItem,
  type SlashItemCategory,
} from "./components/slashMenuItems";

export {
  type BlockCandidate,
} from "./components/LinkAutocompletePopup";

export {
  blocksToTiptapDoc,
  tiptapDocToSnapshots,
  blockRecordsToSnapshotMap,
  extractPlainText,
  extractTocHeadings,
  type BlockSnapshot,
} from "./codec/blockCodec";

export {
  diffBlockSnapshots,
  MutationFlushQueue,
  type EditorSaveState,
  type MutationFlushQueueOptions,
} from "./codec/mutationTracker";

export type { JSONContent as EditorDocument } from "@tiptap/react";
export type { EditorAction, EditorShortcuts } from "./utils/editorActions";
export { nextTaskDue, taskSchedule, type TaskSchedule, type TaskRepeat } from "./utils/taskSchedule";

export {
  BASE62_DIGITS,
  compareOrderKeys,
  generateOrderKeyBetween,
  generateInitialOrderKeys,
} from "./utils/fractionalIndex";

export {
  toPinyinTokens,
  scoreChinesePinyinMatch,
  matchChineseOrPinyin,
} from "./utils/pinyin";

export {
  parseTsvToTableData,
  parseHtmlTableToTableData,
  parseClipboardToTableData,
  tableDataToTiptapNode,
  tiptapNodeToTableData,
  createEmptyTableData,
} from "./utils/tableClipboard";

export { UniqueBlockId, BLOCK_ID_NODE_TYPES } from "./extensions/UniqueBlockId";
export {
  EnhancedTable,
  EnhancedTableRow,
  EnhancedTableHeader,
  EnhancedTableCell,
} from "./extensions/EnhancedTable";
