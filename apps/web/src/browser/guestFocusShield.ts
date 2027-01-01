// Keeps the keyboard where the person is typing while an agent holds a browser tab. An agent's click in the page moves this
// window's focus into the tab's <webview>; the desktop stops the keys that follow, but text from an input method would
// still land in the agent's page, so the focus goes straight back.
export interface GuestFocusShield {
  /** What each state of the tab says (DesktopPreviewTabState.keyboardShielded); the desktop repeats it after an agent's press. */
  setShielded(shielded: boolean): void;
  /** The webview got focus. True when that was not the person's doing. */
  guestFocused(): boolean;
  dispose(): void;
}

/** The webviews of this window that must not keep the person's keyboard: focus is never given back to one of them. */
const shieldedWebviews = new WeakSet<Element>();

export function createGuestFocusShield(webview: HTMLElement, initiallyShielded: boolean): GuestFocusShield {
  const doc = webview.ownerDocument;
  const win = doc.defaultView;
  /** Where the person was before this page got the focus: an app element, or the page of another tab. */
  let before: HTMLElement | null = null;
  let settle: ReturnType<typeof setTimeout> | undefined;
  const isShielded = () => shieldedWebviews.has(webview);
  const setMember = (shielded: boolean) => {
    if (shielded) shieldedWebviews.add(webview);
    else shieldedWebviews.delete(webview);
    webview.toggleAttribute("data-keyboard-shielded", shielded);
  };

  const giveBack = (): void => {
    if (!isShielded() || doc.activeElement !== webview) return;
    const target = before;
    // Let go first: focused straight from one webview to another, the document names the new one while the keys stay in the old.
    webview.blur();
    if (target?.isConnected && !shieldedWebviews.has(target)) target.focus({ preventScroll: true });
  };
  const remember = (): void => {
    const active = doc.activeElement;
    // Focus an agent took somewhere is on its way back and says nothing about the person.
    if (active !== null && shieldedWebviews.has(active)) return;
    // In this page by the person's own choice: when the agent acts again, their typing must not continue elsewhere.
    before = active instanceof HTMLElement && active !== doc.body && active !== webview ? active : null;
  };
  const look = (): void => {
    giveBack();
    remember();
  };
  // The webview's own focus event does not come every time, but this window always loses its focus to a page, and a press in
  // a page is replayed on its webview. The active element is only known afterwards. Leaving for another app keeps it.
  const lookSoon = () => {
    clearTimeout(settle);
    settle = setTimeout(look, 0);
  };
  setMember(initiallyShielded);
  remember();
  doc.addEventListener("focusin", remember, true);
  doc.addEventListener("focusout", lookSoon, true);
  doc.addEventListener("pointerdown", lookSoon, true);
  win?.addEventListener("blur", lookSoon);

  return {
    setShielded(next) {
      setMember(next);
      giveBack();
    },
    guestFocused() {
      look();
      return isShielded();
    },
    dispose() {
      setMember(false);
      clearTimeout(settle);
      doc.removeEventListener("focusin", remember, true);
      doc.removeEventListener("focusout", lookSoon, true);
      doc.removeEventListener("pointerdown", lookSoon, true);
      win?.removeEventListener("blur", lookSoon);
    },
  };
}
