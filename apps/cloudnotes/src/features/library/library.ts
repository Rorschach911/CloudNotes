import type { AttachmentMeta, PageNode } from "@cloudnotes/shared-types";

export type LibraryIndex = {
  attachments: AttachmentMeta[];
  links: [string, string][];
  positions: Record<string, [number, number]>;
};

export function summarizeFiles(files: AttachmentMeta[]) {
  const counts = new Map<string, number>();
  let logical = 0;
  let unique = 0;
  for (const file of files) {
    const count = counts.get(file.blob_id) ?? 0;
    counts.set(file.blob_id, count + 1);
    logical += file.size_bytes;
    if (!count) unique += file.size_bytes;
  }
  return { counts, unique, logical, duplicates: files.length - counts.size };
}

// A parent operation already includes its descendants. Also exclude descendants
// as move targets, even if they're hidden by the current filter.
export function selectionTree(pages: PageNode[], selection: Set<string>) {
  const parents = new Map(pages.map(p => [p.id, p.parent_id]));
  const covered = new Set<string>();
  for (const page of pages) {
    const seen = new Set<string>();
    let parent = page.parent_id;
    while (parent && !seen.has(parent)) {
      if (selection.has(parent)) {
        covered.add(page.id);
        break;
      }
      seen.add(parent);
      parent = parents.get(parent) ?? null;
    }
  }
  return {
    roots: pages.filter(p => selection.has(p.id) && !covered.has(p.id)),
    targets: pages.filter(p => !selection.has(p.id) && !covered.has(p.id)),
    total: new Set([...covered, ...selection]).size,
  };
}
