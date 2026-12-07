<script lang="ts">
  import { modalKeys } from "$lib/modalKeys";
  import type { ClipboardItem } from "$lib/types";

  let { item, useLabel, onUse, onClose }: {
    item: ClipboardItem; useLabel: string; onUse: () => void; onClose: () => void;
  } = $props();

  let body: HTMLElement;

  function handle(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    const line = 40;
    const page = body.clientHeight * 0.9;
    if (e.key === "Escape" || (mod && e.key === "l")) onClose();
    else if (e.key === "Enter") onUse();
    else if (e.key === "ArrowDown" || (e.ctrlKey && e.key === "j")) body.scrollBy(0, line);
    else if (e.key === "ArrowUp" || (e.ctrlKey && e.key === "k")) body.scrollBy(0, -line);
    else if (e.key === "PageDown") body.scrollBy(0, page);
    else if (e.key === "PageUp") body.scrollBy(0, -page);
    else if (e.key === "Home") body.scrollTo(0, 0);
    else if (e.key === "End") body.scrollTo(0, body.scrollHeight);
  }
</script>

<div
  class="absolute inset-0 flex flex-col bg-surface text-fg"
  use:modalKeys={handle}
  oncontextmenu={(e) => { e.preventDefault(); onClose(); }}
  role="dialog"
  aria-modal="true"
  aria-label="Preview"
  tabindex="-1"
>
  <div class="flex items-center justify-between gap-2 px-3 py-2 border-b border-overlay/[0.08] shrink-0">
    <span class="truncate text-[11px] font-semibold text-highlight">{item.description || "Preview"}</span>
    <button onclick={onClose} aria-label="Close preview" class="text-fg/40 hover:text-fg text-[11px]">Esc</button>
  </div>
  <div bind:this={body} class="flex-1 overflow-auto custom-scrollbar p-3 select-text">
    {#if item.is_sensitive}
      <p class="text-[12px] text-fg/50">Encrypted entry: its content is not shown in the preview.</p>
    {:else}
      <pre class="text-[12px] leading-relaxed whitespace-pre-wrap break-words font-mono">{item.raw_content}</pre>
    {/if}
  </div>
  <div class="px-3 py-1.5 border-t border-overlay/[0.08] text-[10px] text-fg/40 shrink-0">
    Enter: {useLabel} · Esc: back
  </div>
</div>
