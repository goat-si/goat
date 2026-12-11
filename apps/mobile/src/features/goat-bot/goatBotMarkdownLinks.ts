import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { parseThreadLinkHref } from "@goat2/shared/threadLinks";

import { resolveMarkdownLinkPresentation } from "../../lib/markdownLinks";
import { resolveMobileThreadLink } from "../../lib/mobileThreadLinks";

export type GoatBotMarkdownLinkTarget =
  | { readonly kind: "thread"; readonly thread: ScopedThreadRef }
  | { readonly kind: "external"; readonly href: string };

/**
 * Where a link in bot text may go: a thread in the shown history's environment, or a web page.
 * Anything else (files, app schemes, scripts) opens nothing, as plain bot text never linked it; nor does an id two
 * other machines hold.
 */
export function goatBotMarkdownLinkTarget(
  href: string,
  environmentId: EnvironmentId | null,
  threadRefs: ReadonlyArray<ScopedThreadRef>,
): GoatBotMarkdownLinkTarget | null {
  const threadId = parseThreadLinkHref(href);
  if (threadId !== null) {
    if (environmentId === null) return null;
    const resolved = resolveMobileThreadLink({
      environmentId,
      threadId,
      contextThreadId: null,
      refs: threadRefs,
    });
    return resolved.kind === "thread" ? { kind: "thread", thread: resolved.ref } : null;
  }
  const link = resolveMarkdownLinkPresentation(href);
  return link.kind === "external" ? { kind: "external", href: link.href } : null;
}
