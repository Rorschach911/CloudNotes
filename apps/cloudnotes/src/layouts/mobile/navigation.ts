import { onBackButtonPress } from "@tauri-apps/api/app";
import { useEffect } from "react";
import { nativeShell } from "@/lib/connection";
import { useTabsStore } from "@/stores/tabsStore";
import { useUiStore } from "@/stores/uiStore";
import { useWorkspaceStore } from "@/stores/workspaceStore";

type Direction = -1 | 1;
type Destination = string | null; // null is the workbench, not an empty stack.

// Keep tab ids in memory only. Each unlocked workspace gets a fresh trail.
export class PageTrail {
  private entries: Destination[] = [null];
  private offset = 0;
  position = 0;

  visit(id: Destination) {
    if (this.entries[this.position - this.offset] === id) return false;
    this.position++;
    this.entries.splice(this.position - this.offset, Infinity, id);
    if (this.entries.length > 100) {
      this.entries.shift();
      this.offset++;
    }
    return true;
  }

  find(position: number, valid: (id: string) => boolean) {
    const direction = Math.sign(position - this.position);
    if (!direction) return;
    for (let i = position; i >= this.offset && i < this.offset + this.entries.length; i += direction) {
      const id = this.entries[i - this.offset];
      if (id !== this.entries[this.position - this.offset] && (id === null || valid(id))) {
        return { id, position: i };
      }
    }
  }
}

export function swipeDirection(dx: number, dy: number, elapsedMs: number): Direction | undefined {
  if (elapsedMs > 700 || Math.abs(dx) < 64 || Math.abs(dx) < 2 * Math.abs(dy)) return;
  return dx > 0 ? -1 : 1;
}

function canStartSwipe(target: EventTarget | null) {
  if (!(target instanceof Element) || target.closest(
    'input, textarea, select, video, audio, canvas, [role="slider"], [role="dialog"], .cn-popover-content',
  )) return false;
  if (document.getSelection()?.isCollapsed === false) return false;
  if (target.closest('[contenteditable="true"]:focus')) return false;
  // Let the grid, timeline, code blocks and other horizontal scrollers pan even at their edges.
  for (let el: Element | null = target; el; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(el).overflowX)) return false;
  }
  return true;
}

function dismissOverlay() {
  const ui = useUiStore.getState();
  if (ui.commandPaletteOpen) ui.setCommandPaletteOpen(false);
  else if (Array.from(document.querySelectorAll(".cn-popover-content")).some(el => el.getClientRects().length)) {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  } else if (document.querySelector('[role="dialog"]')) {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  } else if (ui.mobileDrawerOpen) ui.setMobileDrawerOpen(false);
  else if (ui.inspectorOpen && ui.isMobile) ui.setInspectorOpen(false);
  else return false;
  return true;
}

export function useMobileNavigation(unlocked: boolean, mobile: boolean) {
  const workspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const android = nativeShell() && /Android/i.test(navigator.userAgent);
  // Keep the same trail when a phone rotates past the desktop breakpoint.
  const touchDevice = typeof window !== "undefined" && window.matchMedia?.("(pointer: coarse)").matches;
  const enabled = unlocked && (mobile || android || touchDevice);
  useEffect(() => {
    if (!enabled) return;
    const trail = new PageTrail();
    const browser = !nativeShell();
    const token = performance.now();
    // Browser history never contains page ids, names, or content.
    const marker = () => ({ cloudNotes: token, position: trail.position });
    if (browser) history.replaceState(marker(), "");
    const record = (state: ReturnType<typeof useTabsStore.getState>) => {
      if (state.activeTabId && !state.tabs.some(t => t.id === state.activeTabId && t.workspaceId === workspaceId)) return;
      if (trail.visit(state.activeTabId) && browser) history.pushState(marker(), "");
    };
    record(useTabsStore.getState());
    const unsubscribe = useTabsStore.subscribe((state, prev) => {
      if (state.activeTabId !== prev.activeTabId) record(state);
    });
    const navigate = (position: number, fromBrowser = false) => {
      const workspace = useWorkspaceStore.getState();
      if (!workspaceId || workspace.activeWorkspaceId !== workspaceId) return;
      const tabs = useTabsStore.getState();
      const next = trail.find(position, id => {
        const tab = tabs.tabs.find(t => t.id === id && t.workspaceId === workspaceId);
        return !!tab && workspace.pageTree.some(n => n.id === tab.pageId && !n.is_deleted);
      });
      if (browser && history.state?.cloudNotes === token) {
        const delta = (next?.position ?? trail.position) - (fromBrowser ? position : trail.position);
        if (delta) {
          history.go(delta);
          return;
        }
      }
      if (!next) return;
      trail.position = next.position;
      if (next.id === null) tabs.openHome();
      else tabs.activateTab(next.id);
    };
    const move = (direction: Direction) => {
      if (!dismissOverlay()) navigate(trail.position + direction);
    };
    const onPop = (e: PopStateEvent) => {
      if (e.state?.cloudNotes !== token || e.state.position === trail.position) return;
      if (dismissOverlay()) history.go(trail.position - e.state.position);
      else navigate(e.state.position, true);
    };
    if (browser) window.addEventListener("popstate", onPop);

    let start: { x: number; y: number; time: number } | undefined;
    const cancel = () => { start = undefined; };
    const touchStart = (event: TouchEvent) => {
      cancel();
      if (event.touches.length !== 1 || !canStartSwipe(event.target)) return;
      const touch = event.touches[0];
      start = { x: touch.clientX, y: touch.clientY, time: event.timeStamp };
    };
    const touchEnd = (event: TouchEvent) => {
      if (!start || event.touches.length || event.defaultPrevented || !event.changedTouches.length) return;
      const touch = event.changedTouches[0];
      const direction = swipeDirection(touch.clientX - start.x, touch.clientY - start.y, event.timeStamp - start.time);
      cancel();
      if (direction) move(direction);
    };
    document.addEventListener("touchstart", touchStart, { passive: true });
    document.addEventListener("touchcancel", cancel);
    document.addEventListener("touchend", touchEnd);

    // The OS may claim edge swipes before WebView receives touchend. A Tauri
    // back listener also consumes Back at the workbench instead of exiting.
    let active = true;
    const listener = android ? onBackButtonPress(() => {
      cancel();
      if (active) move(-1);
    }).catch(() => null) : null;
    return () => {
      active = false;
      unsubscribe();
      window.removeEventListener("popstate", onPop);
      document.removeEventListener("touchstart", touchStart);
      document.removeEventListener("touchcancel", cancel);
      document.removeEventListener("touchend", touchEnd);
      void listener?.then(handle => handle?.unregister());
    };
  }, [enabled, workspaceId, android]);
}
