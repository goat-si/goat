import type { RuntimeRequestId } from "@goat2/contracts";

export function resolvePagedRequestSelection<T extends { readonly requestId: RuntimeRequestId }>(
  items: ReadonlyArray<T>,
  selectedRequestId: RuntimeRequestId | null,
): {
  readonly activeItem: T | null;
  readonly index: number;
  readonly count: number;
} {
  if (items.length === 0) {
    return { activeItem: null, index: 0, count: 0 };
  }
  if (selectedRequestId !== null) {
    const matchedIndex = items.findIndex((item) => item.requestId === selectedRequestId);
    if (matchedIndex >= 0) {
      return {
        activeItem: items[matchedIndex] ?? null,
        index: matchedIndex,
        count: items.length,
      };
    }
  }
  return { activeItem: items[0] ?? null, index: 0, count: items.length };
}

export function stepPagedRequestId<T extends { readonly requestId: RuntimeRequestId }>(
  items: ReadonlyArray<T>,
  selectedRequestId: RuntimeRequestId | null,
  delta: -1 | 1,
): RuntimeRequestId | null {
  if (items.length === 0) return null;
  const { index } = resolvePagedRequestSelection(items, selectedRequestId);
  const nextIndex = Math.max(0, Math.min(items.length - 1, index + delta));
  return items[nextIndex]?.requestId ?? null;
}
