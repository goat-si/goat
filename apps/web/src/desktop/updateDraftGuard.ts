// Most drafts are written with each edit. RAM-only uploads, queued-message edits, and an IME
// composition still belong to this renderer, so an update must wait until they are resolved.
const blockers = new Set<string>();
const flushers = new Set<() => boolean>();

export function setUpdateDraftBlocker(source: string, active: boolean): void {
  if (active) blockers.add(source);
  else blockers.delete(source);
}

export function registerUpdateDraftFlusher(flusher: () => boolean): () => void {
  flushers.add(flusher);
  return () => {
    flushers.delete(flusher);
  };
}

export function installUpdateDraftGuard(): () => void {
  let composing = false;
  const start = () => { composing = true; };
  const end = () => { composing = false; };
  const check = (event: Event) => {
    const detail = (event as CustomEvent<{ ready: boolean }>).detail;
    if (!detail) return;
    detail.ready = true;
    let flushed = true;
    for (const flusher of flushers) {
      if (!flusher()) flushed = false;
    }
    if (!flushed || composing || blockers.size > 0 || document.querySelector("[data-volatile-composer-edit]")) {
      event.preventDefault();
    }
  };
  window.addEventListener("compositionstart", start, true);
  window.addEventListener("compositionend", end, true);
  window.addEventListener("goat2:before-update-restart", check);
  return () => {
    window.removeEventListener("compositionstart", start, true);
    window.removeEventListener("compositionend", end, true);
    window.removeEventListener("goat2:before-update-restart", check);
  };
}
