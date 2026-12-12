<script lang="ts">
  import { isLetter } from "$lib/shortcuts";
  import { invoke } from "@tauri-apps/api/core";
  import { modalKeys } from "$lib/modalKeys";
  import type { ClipboardItem } from "$lib/types";

  let { item, useLabel, onUse, onClose }: {
    item: ClipboardItem; useLabel: string; onUse: () => void; onClose: () => void;
  } = $props();

  let body: HTMLElement;
  let image = $state("");
  let imageFailed = $state(false);
  let picture = $state<HTMLImageElement>();
  // null fits the image to the window; a number is its scale over real pixels.
  let zoom = $state<number | null>(null);

  function fitScale(img: HTMLImageElement): number {
    return Math.min(1, body.clientWidth / img.naturalWidth, body.clientHeight / img.naturalHeight);
  }

  function zoomBy(factor: number) {
    if (!picture) return;
    zoom = Math.min(8, Math.max(0.1, (zoom ?? fitScale(picture)) * factor));
  }

  function wheel(e: WheelEvent) {
    if (!picture || !(e.ctrlKey || e.metaKey)) return;
    e.preventDefault();
    zoomBy(e.deltaY < 0 ? 1.25 : 0.8);
  }

  $effect(() => {
    if (item.content_type !== "image") return;
    invoke<string>("get_image", { id: item.id }).then(
      (url) => (image = url),
      () => (imageFailed = true),
    );
  });

  function handle(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    const line = 40;
    const page = body.clientHeight * 0.9;
    if (e.key === "Escape" || (mod && isLetter(e, "l"))) onClose();
    else if (e.key === "Enter") onUse();
    else if (e.key === "+" || e.key === "=") zoomBy(1.25);
    else if (e.key === "-") zoomBy(0.8);
    else if (e.key === "0") zoom = null;
    else if (e.key === "ArrowLeft") body.scrollBy(-line, 0);
    else if (e.key === "ArrowRight") body.scrollBy(line, 0);
    else if (e.key === "ArrowDown" || (e.ctrlKey && isLetter(e, "j"))) body.scrollBy(0, line);
    else if (e.key === "ArrowUp" || (e.ctrlKey && isLetter(e, "k"))) body.scrollBy(0, -line);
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
  <div bind:this={body} onwheel={wheel} class="flex-1 min-h-0 overflow-auto custom-scrollbar p-3 select-text">
    {#if item.content_type === "image"}
      {#if image}
        <button
          type="button"
          onclick={() => (zoom = zoom === null ? 1 : null)}
          class={zoom === null ? "block w-full h-full cursor-zoom-in" : "block w-max mx-auto cursor-zoom-out"}
        >
          <img
            bind:this={picture}
            src={image}
            alt="Clipboard contents"
            class={zoom === null ? "w-full h-full object-scale-down" : "max-w-none"}
            style={zoom === null || !picture ? "" : `width: ${picture.naturalWidth * zoom}px`}
          />
        </button>
      {:else if imageFailed}
        <p class="text-[12px] text-fg/50">This image could not be loaded.</p>
      {/if}
    {:else if item.is_sensitive}
      <p class="text-[12px] text-fg/50">Encrypted entry: its content is not shown in the preview.</p>
    {:else}
      <pre class="text-[12px] leading-relaxed whitespace-pre-wrap break-words font-mono">{item.raw_content}</pre>
    {/if}
  </div>
  <div class="px-3 py-1.5 border-t border-overlay/[0.08] text-[10px] text-fg/40 shrink-0">
    Enter: {useLabel} · Esc: back{#if item.content_type === "image"}
      · Click: actual size · +/− or Ctrl+wheel: zoom · 0: fit{/if}
  </div>
</div>
