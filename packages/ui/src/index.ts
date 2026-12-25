export {
  WOLAI_HIGHLIGHT_COLORS,
  WOLAI_TEXT_COLORS,
  THEME_OPTIONS,
  getHighlightBgVar,
  getTextColorVar,
  resolveTheme,
  applyTheme,
  type WolaiColorDef,
} from "./theme";

export { Button, type ButtonProps, type ButtonVariant, type ButtonSize } from "./components/Button";
export {
  IconButton,
  type IconButtonProps,
  type IconButtonSize,
  type IconButtonVariant,
} from "./components/IconButton";
export { Input, type InputProps, type InputSize } from "./components/Input";
export { Modal, type ModalProps, type ModalSize } from "./components/Modal";
export { Popover, type PopoverProps, type PopoverPlacement } from "./components/Popover";
export { Badge, type BadgeProps, type BadgeVariant, type BadgeSize } from "./components/Badge";
export { Tooltip, type TooltipProps, type TooltipSide } from "./components/Tooltip";
export { Tabs, type TabsProps, type TabItem } from "./components/Tabs";
export {
  Toast,
  ToastProvider,
  useToast,
  type ToastProps,
  type ToastMessage,
  type ToastVariant,
} from "./components/Toast";
export { EmptyState, type EmptyStateProps } from "./components/EmptyState";
export { ThemeSwitcher, type ThemeSwitcherProps } from "./components/ThemeSwitcher";
export {
  HighlightColorPicker,
  type HighlightColorPickerProps,
} from "./components/HighlightColorPicker";
export { EmojiPicker, type EmojiPickerProps } from "./components/EmojiPicker";
export {
  EMOJI_CATALOG,
  EMOJI_CATEGORIES,
  searchEmojis,
  getRecentEmojis,
  recordRecentEmoji,
  type EmojiEntry,
  type EmojiCategoryId,
  type EmojiCategoryMeta,
} from "./components/emojiData";
