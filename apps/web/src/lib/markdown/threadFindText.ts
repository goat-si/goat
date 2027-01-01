import {
  matchInlineSkills,
  formatProviderSkillDisplayName,
  type InlineSkill,
} from "@goat2/client/inline-skills";
import {
  artifactTemplateFromHastProperties,
  renderCodexInlineDirectivesAsMarkdown,
} from "./codexMarkdownDirectives.ts";
import { codexArtifactTemplatePresentationLabel } from "@goat2/client/codex-artifact-templates";
import {
  buildFileLinkParentSuffixByPath,
  splitFilePathPosition,
  fileLinkLabel,
} from "@goat2/client/file-links";
import {
  isMarkdownFileLinkLabel,
  extractMarkdownLinkHrefs,
  extractInlineCodeSpans,
  inlineCodeFilePathCandidate,
  resolveMarkdownFileLinkTarget,
} from "@goat2/client/markdown-links";
import { upgradeLegacyContextMessage } from "../composerContext/composerContextLegacy.ts";
import {
  isAttachmentOnlyBootstrapPrompt,
  parseComposerContextHref,
} from "../composerContext/composerContextReferences.ts";
import { parseAssistantCitationHref } from "@goat2/client/runtime/shared/assistantCitations";
import type { OrchestrationV2ConversationMessage } from "@goat2/contracts";
import { proposedPlanTitle, stripDisplayedPlanMarkdown } from "@goat2/client/proposed-plan-text";
import { resolveUserMessagePresentation } from "@goat2/client/runtime/userMessage";
import { parseRemoteReports } from "@goat2/client/remote-reports";
import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import {
  shouldPreserveAssistantLineBreaks,
  remarkAssistantInsights,
  CHAT_MARKDOWN_REHYPE_PLUGINS,
  CHAT_MARKDOWN_REMARK_PLUGINS,
  CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  CHAT_USER_MARKDOWN_REMARK_PLUGINS,
  decodeMarkdownLinkEscapes,
} from "./markdownPipeline.ts";

// Inline wrappers (including Shiki token spans) must not split a search phrase.
export const THREAD_FIND_BLOCK_TAGS = new Set([
  "address",
  "article",
  "aside",
  "blockquote",
  "br",
  "dd",
  "details",
  "div",
  "dl",
  "dt",
  "figcaption",
  "figure",
  "footer",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hr",
  "li",
  "main",
  "nav",
  "ol",
  "p",
  "pre",
  "section",
  "summary",
  "table",
  "tbody",
  "td",
  "th",
  "thead",
  "tr",
  "ul",
]);

function assistantTextProcessor(lineBreaks = false, renderInsights = false) {
  return unified()
    .use(remarkParse)
    .use(renderInsights ? [remarkAssistantInsights] : [])
    .use(lineBreaks ? CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS : CHAT_MARKDOWN_REMARK_PLUGINS)
    .use(remarkRehype, { allowDangerousHtml: true })
    .use(CHAT_MARKDOWN_REHYPE_PLUGINS);
}
const literalMarkdown = unified().use(remarkParse).use(CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS);
const processors = {
  plan: assistantTextProcessor(),
  assistant: assistantTextProcessor(false, true),
  assistantBreaks: assistantTextProcessor(true, true),
  report: literalMarkdown().use(remarkRehype, { allowDangerousHtml: true }),
  user: literalMarkdown().use(CHAT_USER_MARKDOWN_REMARK_PLUGINS).use(remarkRehype, { allowDangerousHtml: true }),
};

interface TextTree {
  readonly type: string;
  readonly tagName?: string;
  readonly value?: string;
  readonly properties?: {
    readonly href?: unknown;
    readonly src?: unknown;
    readonly dataInlineCode?: unknown;
  };
  readonly children?: ReadonlyArray<TextTree>;
}

function markdownThreadFindText(
  markdown: string,
  kind: keyof typeof processors,
  cwd?: string,
  skills: readonly InlineSkill[] = [],
): string[] {
  const renderer = processors[kind];
  const literalHtml = kind === "user" || kind === "report";
  const tree = renderer.runSync(renderer.parse(markdown), markdown);
  const paths = [
    ...extractMarkdownLinkHrefs(renderCodexInlineDirectivesAsMarkdown(markdown)).map(
      decodeMarkdownLinkEscapes,
    ),
    ...extractInlineCodeSpans(markdown).flatMap((span) => inlineCodeFilePathCandidate(span) ?? []),
  ].flatMap((href) => {
    const target = resolveMarkdownFileLinkTarget(href, cwd);
    return target ? [splitFilePathPosition(target).path] : [];
  });
  const parentSuffixes = buildFileLinkParentSuffixByPath(paths);
  const segments: string[] = [];
  let text = "";
  const flush = () => {
    if (text.trim()) segments.push(text);
    text = "";
  };
  const visit = (node: TextTree, inPre = false, inlineSkills = false) => {
    const href = node.properties?.href ?? node.properties?.src;
    if (kind === "user" && typeof href === "string" && parseComposerContextHref(href)) {
      flush();
      return;
    }
    const citation =
      node.tagName === "a" && typeof href === "string" ? parseAssistantCitationHref(href) : null;
    if (citation) {
      // The quote card is not searched, and it splits the text before it from its comment.
      flush();
      text += (citation.comment ?? "").replace(/\r?\n/g, " ");
      return;
    }
    {
      let candidate: string | null = null;
      if (node.tagName === "a" && typeof href === "string") {
        candidate = href;
      } else if (
        node.tagName === "code" &&
        !inPre &&
        node.properties?.dataInlineCode !== undefined
      ) {
        candidate = inlineCodeFilePathCandidate(
          (node.children ?? []).map((child) => child.value ?? "").join(""),
        );
      }
      const target = candidate ? resolveMarkdownFileLinkTarget(candidate, cwd) : null;
      if (target) {
        const labelText = (node: TextTree): string =>
          node.value ?? (node.children ?? []).map(labelText).join("");
        const label = labelText(node);
        if (node.tagName === "a" && candidate && !isMarkdownFileLinkLabel(label, candidate))
          text += `${label} `;
        text += fileLinkLabel(splitFilePathPosition(target), parentSuffixes);
        return;
      }
    }
    const template = artifactTemplateFromHastProperties(node.properties);
    if (template) {
      flush();
      segments.push(
        template.displayName,
        codexArtifactTemplatePresentationLabel(template.artifactKind),
      );
      return;
    }
    const block = THREAD_FIND_BLOCK_TAGS.has(node.tagName ?? "");
    if (block) flush();
    if (node.type === "text" || (literalHtml && node.type === "raw")) {
      let value = node.value ?? "";
      if (inlineSkills) {
        let cursor = 0;
        const rendered: string[] = [];
        for (const { start, end, skill } of matchInlineSkills(value, skills)) {
          rendered.push(value.slice(cursor, start), formatProviderSkillDisplayName(skill));
          cursor = end;
        }
        rendered.push(value.slice(cursor));
        value = rendered.join("");
      }
      text += inPre ? value : value.replace(/\r\n|\r|\n/g, " ");
    }
    const renderSkills =
      node.tagName === "code" || node.tagName === "a"
        ? false
        : inlineSkills || node.tagName === "p" || node.tagName === "li";
    const children = node.children ?? [];
    for (const [index, child] of children.entries()) {
      if (child.type === "text" && child.value === "\n" && children[index - 1]?.tagName === "br")
        continue;
      visit(child, inPre || node.tagName === "pre", renderSkills);
    }
    if (block) flush();
  };
  visit(tree);
  flush();
  return segments;
}

/** Plans render `$skill` tokens literally (no skill chips), so they are indexed as written. */
export function searchablePlanSegments(markdown: string, cwd?: string): readonly string[] {
  return [
    proposedPlanTitle(markdown) ?? "Proposed plan",
    ...markdownThreadFindText(stripDisplayedPlanMarkdown(markdown), "plan", cwd),
  ];
}

export function searchableMessageSegments(
  message: Pick<OrchestrationV2ConversationMessage, "role" | "text" | "streaming" | "context"> &
    Partial<Pick<OrchestrationV2ConversationMessage, "id" | "createdBy" | "creationSource" | "scheduledTaskId">>,
  cwd?: string,
  skills: readonly InlineSkill[] = [],
): readonly string[] | null {
  if (message.role === "user") {
    // Clients hide this prompt, so find must not match text nobody can see.
    if (isAttachmentOnlyBootstrapPrompt(message.text)) return [];
    if (message.createdBy === "agent") {
      const { attribution, text } = resolveUserMessagePresentation(message);
      const frame = attribution === "agent" || attribution === "goat2" ? parseRemoteReports(text) : null;
      if (frame) {
        return [...frame.reports.map((report) => report.body), frame.outside].flatMap((body) =>
          markdownThreadFindText(body, "report"),
        );
      }
    }
    const text = message.context ? message.text : upgradeLegacyContextMessage(message.text).text;
    return markdownThreadFindText(text, "user", cwd, skills);
  }
  if (message.role !== "assistant") return null;
  return markdownThreadFindText(
    message.text || (message.streaming ? "" : "(empty response)"),
    shouldPreserveAssistantLineBreaks(message.text) ? "assistantBreaks" : "assistant",
    cwd,
    skills,
  );
}
