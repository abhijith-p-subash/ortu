<script lang="ts">
  import { modalKeys } from "$lib/modalKeys";

  let { message, onConfirm, onCancel }: {
    message: string; onConfirm: () => void; onCancel: () => void;
  } = $props();

  function handle(e: KeyboardEvent) {
    // A held key must not confirm by itself.
    if (e.repeat) return;
    if (e.key === "Enter") onConfirm();
    else if (e.key === "Escape") onCancel();
  }
</script>

<div
  class="absolute inset-0 bg-black/70 backdrop-blur-md flex items-center justify-center p-4"
  use:modalKeys={handle}
  onclick={(e) => { if (e.target === e.currentTarget) onCancel(); }}
  role="presentation"
>
  <div class="modal-box w-full max-w-xs" role="alertdialog" aria-modal="true">
    <p class="text-[13px] text-fg/70 leading-relaxed mb-5">{message}</p>
    <div class="flex justify-end gap-2">
      <button onclick={onCancel} class="btn-ghost">Cancel (Esc)</button>
      <button onclick={onConfirm} class="btn-primary">Confirm (Enter)</button>
    </div>
  </div>
</div>
