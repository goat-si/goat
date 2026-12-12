import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { parseThreadLinkHref } from "@goat2/shared/threadLinks";

import { resolveMarkdownLinkPresentation } from "../../lib/markdownLinks";
import { resolveMobileThreadLink } from "../../lib/mobileThreadLinks";
import { fileRoutePathSegments, resolveFileLinkPath } from "../files/filePath";

export type GoatBotMarkdownLinkTarget =
  | { readonly kind: "thread"; readonly thread: ScopedThreadRef }
  | { readonly kind: "external"; readonly href: string }
  | {
      readonly kind: "file";
      readonly environmentId: EnvironmentId;
      /** The conversation whose workspace the path belongs to, as a thread's file links do. */
      readonly threadId: string;
      readonly path: string;
      readonly line?: number;
    };

/**
 * Where a link in bot text may go: a thread in the shown history's environment, a web page, or a
 * file or folder (a path, `file://` address or `path#L10` line) in the file viewer of the
 * conversation's machine, as the thread view opens one. Anything else (app schemes, scripts,
 * `data:`, mail) opens nothing; nor does an id two other machines hold, or a file without the
 * conversation it belongs to.
 */
export function goatBotMarkdownLinkTarget(
  href: string,
  environmentId: EnvironmentId | null,
  threadRefs: ReadonlyArray<ScopedThreadRef>,
  conversationThreadId: string | null = null,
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
  if (link.kind === "external") return { kind: "external", href: link.href };
  if (link.kind !== "file" || environmentId === null || conversationThreadId === null) return null;
  const path = resolveFileLinkPath(null, link.path);
  if (path === null) return null;
  return {
    kind: "file",
    environmentId,
    threadId: conversationThreadId,
    path,
    ...(link.line === undefined ? {} : { line: link.line }),
  };
}

/** The file viewer route a file link opens. */
export function goatBotFileRouteParams(
  target: Extract<GoatBotMarkdownLinkTarget, { readonly kind: "file" }>,
): ReactNavigation.RootParamList["ThreadFile"] {
  return {
    environmentId: String(target.environmentId),
    threadId: target.threadId,
    path: fileRoutePathSegments(target.path),
    ...(target.line === undefined ? {} : { line: String(target.line) }),
  };
}
