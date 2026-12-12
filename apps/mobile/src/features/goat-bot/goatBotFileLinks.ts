import { goatBotFileRouteParams, type GoatBotMarkdownLinkTarget } from "./goatBotMarkdownLinks";

/**
 * Opens a file link from bot text in the file viewer, on the app's root navigator as the thread
 * view's links do. The navigator is loaded when a link is tapped, so drawing bot text never
 * touches it; a tap before the navigator is ready opens nothing.
 */
export function openGoatBotFileLink(
  target: Extract<GoatBotMarkdownLinkTarget, { readonly kind: "file" }>,
): Promise<void> {
  return import("../../lib/rootNavigation").then(({ rootNavigationRef }) => {
    if (!rootNavigationRef.isReady()) return;
    rootNavigationRef.navigate("ThreadFile", goatBotFileRouteParams(target));
  });
}
