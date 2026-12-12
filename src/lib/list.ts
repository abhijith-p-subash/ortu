import { platform } from "@tauri-apps/plugin-os";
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

let painting = false;
let lastMove = 0;

/**
 * Key repeats can arrive faster than the webview paints (notably WebKitGTK).
 * Queued, they keep moving the selection after the key is released. A repeat is
 * dropped when it comes too soon after the last move, or that move has not been
 * painted yet. e.timeStamp is not used: WebKitGTK's does not share the clock of
 * performance.now().
 */
export function dropRepeat(e: KeyboardEvent): boolean {
  // Windows keeps up with its key repeat rate; capping it there only slows it.
  if (platform() !== "linux") return false;
  const now = performance.now();
  if (e.repeat && (painting || now - lastMove < 50)) return true;
  painting = true;
  lastMove = now;
  requestAnimationFrame(() => requestAnimationFrame(() => (painting = false)));
  return false;
}
