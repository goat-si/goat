// Bridge (lane P5-U, docs/PROVENANCE.md): v1's DOM context menu (contextMenuFallback.ts:430, lifted verbatim) appends each
// menu level to <body>. GOAT 2 scopes v1 CSS to [data-v1], so there the menu would draw unstyled. Like the base-ui portal
// bridge (base-ui/portalRoot.ts), the menus go into the one [data-v1][data-v1-portal] root instead: only elements the
// fallback marks data-context-menu="true" are redirected, before it measures them (clampMenuPosition), so they are
// measured with v1's styles. Installed once, by the localApi seam that hands out showContextMenuFallback.
import { v1PortalRoot } from "./base-ui/portalRoot";

let installed = false;

export function installV1ContextMenuPortal(): void {
  if (installed || typeof document === "undefined") return;
  installed = true;
  const body = document.body;
  const append = body.appendChild.bind(body);
  body.appendChild = function <T extends Node>(node: T): T {
    if (node instanceof HTMLElement && node.dataset.contextMenu === "true") return v1PortalRoot().appendChild(node);
    return append(node);
  };
}
