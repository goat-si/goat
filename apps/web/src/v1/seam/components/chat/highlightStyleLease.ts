// The v1 CSS scope adds these markers to its custom-highlight selectors. Keep
// each boundary active until its last find or citation consumer has released it.
const leases = new WeakMap<Element, Map<string, number>>();

export function acquireHighlightStyle(source: Element, kind: "find" | "citation"): () => void {
  const boundary = source.closest("[data-v1]");
  if (!boundary) return () => {};
  const attribute = `data-goat-${kind}-highlight-active`;
  let counts = leases.get(boundary);
  if (!counts) leases.set(boundary, (counts = new Map()));
  const activeCounts = counts;
  activeCounts.set(attribute, (activeCounts.get(attribute) ?? 0) + 1);
  boundary.setAttribute(attribute, "");
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const remaining = (activeCounts.get(attribute) ?? 1) - 1;
    if (remaining) activeCounts.set(attribute, remaining);
    else {
      activeCounts.delete(attribute);
      boundary.removeAttribute(attribute);
      if (!activeCounts.size) leases.delete(boundary);
    }
  };
}
