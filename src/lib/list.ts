import type { ClipboardItem } from "$lib/types";

/** Pinned and grouped entries were kept on purpose, so deleting them asks first. */
export function needsDeleteConfirm(item: ClipboardItem, userGroups: string[]): boolean {
  return item.is_permanent || (item.groups ?? []).some((g) => userGroups.includes(g));
}

/** Where PageUp, PageDown, Home and End move the selection; null for other keys. */
export function jumpTarget(key: string, index: number, total: number, page: number): number | null {
  const last = Math.max(0, total - 1);
  if (key === "Home") return 0;
  if (key === "End") return last;
  if (key === "PageUp") return Math.max(0, index - page);
  if (key === "PageDown") return Math.min(last, index + page);
  return null;
}

/** How many rows fit in the visible part of the list, keeping one for context. */
export function pageSize(list: HTMLElement | null | undefined): number {
  const row = list?.querySelector<HTMLElement>("[data-index]");
  if (!list || !row?.offsetHeight) return 5;
  return Math.max(1, Math.floor(list.clientHeight / row.offsetHeight) - 1);
}
