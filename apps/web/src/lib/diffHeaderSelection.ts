import type { MouseEvent as ReactMouseEvent } from "react";

/**
 * True when a click on a diff header ends a text-selection drag (including selections
 * inside Pierre's Shadow DOM), so dragging to copy a file path never opens or collapses it.
 */
export function isDiffHeaderSelectionClick(
  event: ReactMouseEvent<HTMLElement>,
  composedPath: readonly EventTarget[] = event.nativeEvent.composedPath?.() ?? [],
): boolean {
  if (event.detail === 0) return false;
  const boundary = event.currentTarget;
  const containsThroughShadow = (node: Node | null): boolean => {
    let current: Node | null = node;
    while (current !== null) {
      if (boundary.contains(current)) return true;
      const root = current.getRootNode();
      current = root instanceof ShadowRoot ? root.host : null;
    }
    return false;
  };
  const selection = window.getSelection();
  if (selection && !selection.isCollapsed) {
    for (let index = 0; index < selection.rangeCount; index += 1) {
      const range = selection.getRangeAt(index);
      if (
        !range.collapsed &&
        (containsThroughShadow(range.startContainer) || containsThroughShadow(range.endContainer))
      ) {
        return true;
      }
    }
  }
  for (const node of composedPath) {
    if (node instanceof ShadowRoot) {
      const shadowSelection = (
        node as ShadowRoot & { readonly getSelection?: () => Selection | null }
      ).getSelection?.();
      if (shadowSelection && !shadowSelection.isCollapsed) return true;
    }
  }
  return false;
}

export function handleDiffPanelHeaderClick(
  event: ReactMouseEvent<HTMLElement>,
  handlers: {
    readonly onOpenFile: (filePath: string) => void;
    readonly onToggleHeaderPath: (filePath: string) => void;
  },
): void {
  const composedPath = event.nativeEvent.composedPath?.() ?? [];
  if (isDiffHeaderSelectionClick(event, composedPath)) return;
  for (const node of composedPath) {
    if (!(node instanceof HTMLElement)) continue;
    // Header buttons own their clicks; bubbling a chevron click would toggle twice.
    if (node instanceof HTMLButtonElement || node instanceof HTMLAnchorElement) return;
  }
  const title = composedPath.find(
    (node): node is HTMLElement => node instanceof HTMLElement && node.hasAttribute("data-title"),
  );
  const filePath = title?.textContent;
  if (filePath) {
    handlers.onOpenFile(filePath);
    return;
  }
  const header = composedPath.find(
    (node): node is HTMLElement =>
      node instanceof HTMLElement && node.hasAttribute("data-diffs-header"),
  );
  const headerFilePath = header?.querySelector("[data-title]")?.textContent;
  if (headerFilePath) handlers.onToggleHeaderPath(headerFilePath);
}

export function handlePrDiffHeaderClick(
  event: ReactMouseEvent<HTMLElement>,
  onToggleFilePath: (path: string) => void,
): void {
  const composedPath = event.nativeEvent.composedPath?.() ?? [];
  if (isDiffHeaderSelectionClick(event, composedPath)) return;
  for (const node of composedPath) {
    if (!(node instanceof HTMLElement)) continue;
    if (
      node instanceof HTMLButtonElement ||
      node instanceof HTMLAnchorElement ||
      node.hasAttribute("data-viewed-toggle")
    ) {
      return;
    }
    if (node.hasAttribute("data-diffs-header")) {
      const path = node.querySelector("[data-title]")?.textContent?.trim();
      if (path) onToggleFilePath(path);
      return;
    }
  }
}
