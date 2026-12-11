// Ref-counted set of right-panel thread keys currently mounted/viewed on screen.
// Kept in a leaf module so Goat2BrowserHost and V1ThreadRightPanel share it without a circular import.
const viewedCounts = new Map<string, number>();

export function retainViewedRightPanelThread(threadKey: string): () => void {
  viewedCounts.set(threadKey, (viewedCounts.get(threadKey) ?? 0) + 1);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const next = (viewedCounts.get(threadKey) ?? 0) - 1;
    if (next <= 0) viewedCounts.delete(threadKey);
    else viewedCounts.set(threadKey, next);
  };
}

export function isViewedRightPanelThread(threadKey: string): boolean {
  return (viewedCounts.get(threadKey) ?? 0) > 0;
}
