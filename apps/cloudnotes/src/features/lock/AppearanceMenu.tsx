import { IconButton, Popover, ThemeSwitcher } from "@cloudnotes/ui";
import { Palette } from "lucide-react";
import { useUiStore } from "@/stores/uiStore";

export function AppearanceMenu() {
  const theme = useUiStore((state) => state.theme);
  const setTheme = useUiStore((state) => state.setTheme);
  return (
    <Popover
      placement="bottom-end"
      trigger={<IconButton label="切换外观" size="md"><Palette size={18} /></IconButton>}
      content={(close) => (
        <ThemeSwitcher
          value={theme}
          variant="menu"
          onChange={(mode) => { setTheme(mode); close(); }}
        />
      )}
    />
  );
}
