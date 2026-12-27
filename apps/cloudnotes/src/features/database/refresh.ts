import { useEffect, useMemo, useRef, type FocusEvent } from "react";
import { useWorkspaceStore } from "@/stores/workspaceStore";

type Load = (silent: boolean, current: () => boolean) => Promise<void>;

// A signal must survive a failed status read, an in-flight previous response,
// a focused editor, and the write started by that editor's blur handler.
export class DatabaseRefresh {
  private serial = 0;
  private pending = false;
  private loading = false;
  private editing = false;
  private focused?: HTMLElement;
  private writes = 0;
  private closed = true;
  private ready = false;

  constructor(private readonly load: Load) {}

  open() {
    this.closed = false;
    this.refresh();
  }
  close() {
    this.closed = true;
    this.serial++;
    this.pending = this.loading = this.editing = false;
    this.focused = undefined;
  }

  private deferRead() {
    if (this.loading) {
      this.serial++;
      this.pending = true;
      this.loading = false;
    }
  }

  private drain = () => {
    // A popover can remove its focused text field without firing blur.
    if (this.focused && !this.focused.isConnected) {
      this.focused = undefined;
      this.editing = false;
    }
    if (this.pending && !this.closed && !this.editing && !this.writes) {
      this.pending = false;
      this.loading = true;
      const serial = ++this.serial;
      const current = () => !this.closed && serial === this.serial;
      void this.load(this.ready, current).finally(() => {
        if (current()) {
          this.ready = true;
          this.loading = false;
        }
      });
    }
  };

  refresh = () => {
    this.pending = true;
    this.drain();
  };

  focus = () => {
    this.editing = true;
    this.deferRead();
  };

  blur = () => {
    this.editing = false;
    this.focused = undefined;
    // React dispatches onBlurCapture before a cell starts its save.
    queueMicrotask(this.drain);
  };

  get events() {
    const isInput = (e: FocusEvent) => (e.target as HTMLElement)
      .matches("input:not([type=radio]):not([type=checkbox]),textarea,[contenteditable=true]");
    return {
      onFocusCapture: (e: FocusEvent) => {
        if (isInput(e)) {
          this.focused = e.target as HTMLElement;
          this.focus();
        }
      },
      onBlurCapture: (e: FocusEvent) => { if (isInput(e)) this.blur(); },
    };
  }

  async write<T>(save: Promise<T>): Promise<T> {
    this.writes++;
    this.deferRead();
    try {
      return await save;
    } finally {
      this.writes--;
      this.drain();
    }
  }
}

export function useDatabaseRefresh(workspaceId: string, load: Load) {
  const revision = useWorkspaceStore((s) =>
    s.activeWorkspaceId === workspaceId ? s.remoteRevision : null);
  const previous = useRef(revision);
  const gate = useMemo(() => new DatabaseRefresh(load), [load]);
  useEffect(() => {
    gate.open();
    return () => gate.close();
  }, [gate]);
  useEffect(() => {
    if (revision !== null && revision !== previous.current) gate.refresh();
    previous.current = revision;
  }, [revision, gate]);
  return gate;
}
