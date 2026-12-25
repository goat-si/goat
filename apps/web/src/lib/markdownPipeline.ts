// Seam (lane F, owner 2026-11-30, gaps seen in Dev 9514279 and 52290b4): v1 apps/web/src @916b5ccc imports
// @goat2/shared/markdownPipeline (packages/shared/src/markdownPipeline.ts, lifted byte-identical, used in place at packages/shared). Everything is
// v1's except two GOAT 2 deltas for assistant answers:
// 1. shouldPreserveAssistantLineBreaks is true for every assistant answer, so a single newline renders as a line break
//    (remarkBreaks, v1's CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS). v1 keeps them only in a '\u2605 Insight' block
//    (markdownPipeline.ts:770-771; TimelineAssistantRows.tsx:65/107 pass it to ChatMarkdown), which turned line-by-line
//    answers ('1\n2\n…\n200') into one paragraph. The owner left the choice to lane F.
// 2. Single-tilde strikethrough is off: both assistant lists end with [remarkGfm, { singleTilde: false }], which
//    reconfigures their remark-gfm entry the way v1's CHAT_USER_MARKDOWN_REMARK_PLUGINS does for user messages
//    (markdownPipeline.ts:306-311). Korean answers write ranges with '~' ('1만~2만 줄, 3~4일'), and v1's GFM default struck
//    the text between two of them; ~~double~~ still strikes.
// 3. G25-5 & INLINE-THREAD-REF-01: Antigravity `conversation://<uuid>` links and composer `thread:<id>` /
//    `thread:<host>:<id>` links are normalized and allowed through rehype-sanitize while malformed
//    `conversation:...` or `thread:...` links are stripped before sanitization.
// 4. P0-03.1 (GOAT 1 #3302): `data-alert` on a blockquote survives sanitizing only with a known alert kind. v1 allowed any
//    value (markdownPipeline.ts:245), so raw HTML `<blockquote data-alert="constructor">` reached ChatMarkdown, whose
//    GITHUB_ALERT_PRESENTATIONS lookup returned Object.prototype.constructor and crashed the renderer.
// 5. #7315: a Codex app link to a session (codex://threads/<uuid>) survives; any other codex: link is stripped.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import rehypeSanitize from "rehype-sanitize";
import remarkGfm from "remark-gfm";
import type { Pluggable, PluggableList } from "unified";
import * as v1 from "@goat2/shared/markdownPipeline";
import {
  CODEX_THREAD_LINK_PREFIX,
  COMPOSER_THREAD_LINK_PREFIX,
  CONVERSATION_LINK_HREF_PREFIX,
  CONVERSATION_LINK_PROTOCOL,
  parseComposerThreadLinkHref,
  parseConversationLinkHref,
} from "./threadLinks.ts";
import { codexSessionOfHref } from "@goat2/client/thread-link-paste";
import { parseThreadAppLinkHref } from "./threadAppLinks.ts";
import { ARTIFACT_LINK_PROTOCOL } from "@goat2/shared/artifactLinks";

export * from "@goat2/shared/markdownPipeline";

export function shouldPreserveAssistantLineBreaks(_text: string): boolean {
  return true;
}

const NO_SINGLE_TILDE: Pluggable = [remarkGfm, { singleTilde: false }];

export const CHAT_MARKDOWN_REMARK_PLUGINS: PluggableList = [...v1.CHAT_MARKDOWN_REMARK_PLUGINS, NO_SINGLE_TILDE];

export const CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS: PluggableList = [
  ...v1.CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  NO_SINGLE_TILDE,
];

interface HastNodeLike {
  readonly type?: string;
  readonly tagName?: string;
  properties?: Record<string, unknown>;
  readonly children?: ReadonlyArray<HastNodeLike>;
}

const CONVERSATION_SCHEME_RE = /^[\u0000-\u0020]*conversation:/i;
const CODEX_SCHEME_RE = /^[\u0000-\u0020]*codex:/i;
const COMPOSER_THREAD_LINK_PROTOCOL = "thread";
const COMPOSER_THREAD_SCHEME_RE = /^[\u0000-\u0020]*thread:/i;
// #5665: a desktop channel's thread link (goat2-nightly://threads/<id>) in a message is GOAT's thread link: it is turned
// into the composer `thread:` form before sanitizing, which would drop the unknown scheme.
const CHANNEL_THREAD_SCHEME_RE = /^[\u0000-\u0020]*goat2(?:-[a-z0-9]+)?:\/\/threads\//i;

/** Kinds remarkGithubAlerts (GITHUB_ALERT_MARKER) and remarkAssistantInsights emit; ChatMarkdown has a presentation for each. */
export const MARKDOWN_ALERT_KINDS = ["note", "tip", "important", "warning", "caution", "insight"] as const;

type SanitizeAttributeList = ReadonlyArray<string | readonly [string, ...Array<string | number | boolean | RegExp>]>;

function withAllowedAlertKinds(attributes: Record<string, SanitizeAttributeList | undefined> | undefined) {
  const blockquote = (attributes?.blockquote ?? []).filter(
    (attribute) => (Array.isArray(attribute) ? attribute[0] : attribute) !== "dataAlert",
  );
  return { ...attributes, blockquote: [...blockquote, ["dataAlert", ...MARKDOWN_ALERT_KINDS]] };
}

function normalizeComposerThreadHref(href: string): string | undefined {
  const canonicalScheme = href.trim().replace(/^thread:/i, COMPOSER_THREAD_LINK_PREFIX);
  const parsed = parseComposerThreadLinkHref(canonicalScheme);
  if (!parsed) return undefined;
  return parsed.host
    ? `${COMPOSER_THREAD_LINK_PREFIX}${encodeURIComponent(parsed.host)}:${encodeURIComponent(parsed.threadId)}`
    : `${COMPOSER_THREAD_LINK_PREFIX}${encodeURIComponent(parsed.threadId)}`;
}

function rehypeNormalizeConversationLinks() {
  return (tree: HastNodeLike) => {
    const visit = (node: HastNodeLike) => {
      if (node.type === "element" && node.tagName === "a") {
        const href = node.properties?.href;
        if (typeof href === "string" && CONVERSATION_SCHEME_RE.test(href)) {
          const conversationId = parseConversationLinkHref(href.trim());
          node.properties = {
            ...node.properties,
            href: conversationId !== null ? `${CONVERSATION_LINK_HREF_PREFIX}${conversationId}` : undefined,
          };
        } else if (typeof href === "string" && COMPOSER_THREAD_SCHEME_RE.test(href)) {
          node.properties = {
            ...node.properties,
            href: normalizeComposerThreadHref(href),
          };
        } else if (typeof href === "string" && CODEX_SCHEME_RE.test(href)) {
          const session = codexSessionOfHref(href.trim());
          node.properties = { ...node.properties, href: session === null ? undefined : CODEX_THREAD_LINK_PREFIX + session };
        } else if (typeof href === "string" && CHANNEL_THREAD_SCHEME_RE.test(href)) {
          const link = parseThreadAppLinkHref(href.trim());
          node.properties = {
            ...node.properties,
            href:
              link === null
                ? undefined
                : link.machineId === null
                  ? `${COMPOSER_THREAD_LINK_PREFIX}${encodeURIComponent(link.threadId)}`
                  : `${COMPOSER_THREAD_LINK_PREFIX}${encodeURIComponent(link.machineId)}:${encodeURIComponent(link.threadId)}`,
          };
        }
      }
      node.children?.forEach(visit);
    };
    visit(tree);
  };
}

function withConversationLinkSanitizer(plugins: PluggableList): PluggableList {
  const out: PluggableList = [];
  for (const entry of plugins) {
    if (Array.isArray(entry) && entry[0] === rehypeSanitize && entry[1] && typeof entry[1] === "object") {
      const schema = entry[1] as {
        readonly protocols?: { readonly href?: ReadonlyArray<string>; readonly [key: string]: unknown };
        readonly attributes?: Record<string, SanitizeAttributeList | undefined>;
        readonly [key: string]: unknown;
      };
      const hrefProtocols = [...(schema.protocols?.href ?? [])];
      if (!hrefProtocols.includes(CONVERSATION_LINK_PROTOCOL)) {
        hrefProtocols.push(CONVERSATION_LINK_PROTOCOL);
      }
      if (!hrefProtocols.includes(COMPOSER_THREAD_LINK_PROTOCOL)) {
        hrefProtocols.push(COMPOSER_THREAD_LINK_PROTOCOL);
      }
      // goat-artifact://v1/<id>: ChatMarkdown's URL transform keeps only a well-formed one.
      hrefProtocols.push(ARTIFACT_LINK_PROTOCOL, "codex");
      out.push(rehypeNormalizeConversationLinks);
      out.push([
        rehypeSanitize,
        {
          ...schema,
          attributes: withAllowedAlertKinds(schema.attributes),
          protocols: {
            ...schema.protocols,
            href: hrefProtocols,
          },
        },
      ]);
    } else {
      out.push(entry);
    }
  }
  return out;
}

export const CHAT_MARKDOWN_REHYPE_PLUGINS: PluggableList = withConversationLinkSanitizer(v1.CHAT_MARKDOWN_REHYPE_PLUGINS);
