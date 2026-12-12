/**
 * Gives an open dialog the whole keyboard: it listens in the capture phase, so
 * neither the focused element nor the page shortcuts behind it see the key.
 */
export function modalKeys(_node: HTMLElement, handle: (e: KeyboardEvent) => void) {
  const listener = (e: KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
    handle(e);
  };
  window.addEventListener("keydown", listener, true);
  return {
    destroy: () => window.removeEventListener("keydown", listener, true),
  };
}
