// Bridge (docs/PROVENANCE.md): v1's showContextMenuFallback (lifted verbatim, contextMenuFallback.ts:430) appends each
// menu level to <body>, where GOAT 2's v1 CSS (scoped to [data-v1], postcss.config.js) does not reach: no menu glass,
// unsized icons, no height limit (P5-T Dev check on e2a1add82a90). While a menu is open, every menu level that lands on
// <body> moves into the [data-v1][data-v1-portal] root (base-ui/portalRoot.ts), as lifted portals do. The move keeps the
// element, its listeners and its fixed position; the menu code holds element references, so dismissal still works.
import type { ContextMenuItem } from "@goat/contracts";
import { showContextMenuFallback } from "../contextMenuFallback";
import { v1PortalRoot } from "./base-ui/portalRoot";

const isMenu = (node: Node): node is HTMLElement => node instanceof HTMLElement && node.dataset.contextMenu === "true";

export function showV1ContextMenu<T extends string>(
  items: readonly ContextMenuItem<T>[],
  position?: { x: number; y: number },
): Promise<T | null> {
  const root = v1PortalRoot();
  const adopt = (node: Node) => { if (isMenu(node) && node.parentElement === document.body) root.appendChild(node); };
  // Submenus open later (hover): watch <body> until the menu settles.
  const watch = new MutationObserver((records) => { for (const r of records) r.addedNodes.forEach(adopt); });
  watch.observe(document.body, { childList: true });
  const shown = showContextMenuFallback(items, position);
  // The first level is appended synchronously; move it before the next paint.
  document.body.childNodes.forEach(adopt);
  return shown.finally(() => watch.disconnect());
}
