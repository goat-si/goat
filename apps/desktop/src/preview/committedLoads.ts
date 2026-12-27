// Whether a guest's current main-frame load has shown its document. A connection can break off after that: Electron
// reports did-fail-load as for a page that never arrived, but what did arrive is there to read.
const committed = new WeakSet<Electron.WebContents>();

/** Follows the guest's loads. Call it before any other listener of the guest reads committedMark. */
export function watchCommittedLoads(wc: Electron.WebContents): void {
  wc.on("did-start-navigation", (event) => {
    if (event.isMainFrame && !event.isSameDocument) committed.delete(wc);
  });
  wc.on("did-navigate", () => void committed.add(wc));
}

/** The mark a failed load carries when its document had arrived. */
export const committedMark = (wc: Electron.WebContents): { readonly committed?: true } => (committed.has(wc) ? { committed: true } : {});
