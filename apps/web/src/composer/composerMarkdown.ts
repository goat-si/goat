// Markdown <-> TipTap JSON conversion, ProseMirror caret visual-edge detection, and send-shortcut logic.
// Adapted from GOAT v1 apps/web/src/composer-rich-text-doc.ts, composer-rich-text.ts, and composer-logic.ts
// (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import type { JSONContent } from "@tiptap/core";
import type { Mark as ProseMirrorMark, Node as ProseMirrorNode } from "@tiptap/pm/model";
import type { EditorState } from "@tiptap/pm/state";
import type { EditorView } from "@tiptap/pm/view";
import type { ClientSettings } from "@goat2/contracts/settings";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { composerFileLinkPath } from "../../../../packages/shared/src/composerTrigger.ts";
import {
  isMarkdownFileLinkLabel,
  parseMarkdownFileLink,
  safeDecodeURIComponent,
} from "../../../../packages/shared/src/markdownLinks.ts";
import {
  createCapabilityChipAttrs,
  type SkillChipAttrs,
  type TabChipAttrs,
} from "./composerChipNodes.tsx";
import { unescapeReadableLinkLabel } from "./composerChipLinks.ts";
import { matchTabRecordForMarkdownLink } from "./composerContextRecords.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

export type ComposerSendShortcut = ClientSettings["sendShortcut"];

export interface ComposerEnterEventLike {
  readonly key: string;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly repeat?: boolean;
  readonly isComposing?: boolean;
  readonly keyCode?: number;
}

/**
 * Returns true when the selection sits inside a codeBlock or listItem so plain Enter
 * inserts a newline / continues the list instead of submitting (v1 ComposerPromptEditorTiptap.tsx:1177-1219).
 */
export function isSelectionInMultilineBlock(state: EditorState): boolean {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth > 0; depth -= 1) {
    const name = $from.node(depth).type.name;
    if (name === "codeBlock" || name === "listItem") return true;
  }
  return false;
}

export interface ComposerEnterSubmission {
  readonly alternateModifier: boolean;
}

/**
 * Resolves whether an Enter keydown inside the composer submits normally, submits with the one-shot
 * opposite-mode follow-up modifier (`Mod+Enter` when plain Enter sends, `Mod+Shift+Enter` when `Mod+Enter`
 * sends, only while `isRunning` is true), or returns `null` to insert a newline.
 * Honors `ClientSettings["sendShortcut"]` and preserves CJK IME guards (`isComposing || keyCode === 229`).
 * Adapted from GOAT v1 `apps/web/src/composer-logic.ts:51-93` and `apps/web/src/keybindings.ts:138-154` (@916b5ccc1b2).
 */
export function resolveComposerEnterSubmission(input: {
  readonly event: ComposerEnterEventLike;
  readonly sendShortcut: ComposerSendShortcut | undefined;
  readonly prompt: string;
  readonly macPlatform: boolean;
  readonly inMultilineBlock?: boolean;
  readonly isRunning?: boolean;
}): ComposerEnterSubmission | null {
  const {
    event,
    sendShortcut = "enter",
    prompt,
    macPlatform,
    inMultilineBlock = false,
    isRunning = false,
  } = input;
  if (event.key !== "Enter" || event.repeat || event.altKey) return null;

  const mod = macPlatform ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  const hasNonPlatformMod = macPlatform ? event.ctrlKey : event.metaKey;
  if (hasNonPlatformMod) return null;
  if (!mod && (event.isComposing || event.keyCode === 229)) return null;

  const requiresMod =
    sendShortcut === "mod-enter" ||
    (sendShortcut === "mod-enter-multiline" && /[\r\n]/.test(prompt));

  if (requiresMod) {
    if (!mod) return null;
    if (event.shiftKey) {
      return isRunning ? { alternateModifier: true } : null;
    }
    return { alternateModifier: false };
  }

  if (event.shiftKey) return null;
  if (mod) {
    return { alternateModifier: isRunning };
  }
  // Inside a codeBlock or listItem, plain Enter inserts a newline / splits the list; Mod+Enter still submits.
  if (inMultilineBlock) {
    return null;
  }
  return { alternateModifier: false };
}

/**
 * Decides whether an Enter keydown inside the composer should submit the prompt or insert a newline.
 * Honors ClientSettings["sendShortcut"] ("enter" | "mod-enter-multiline" | "mod-enter") and guards IME composition.
 * Adapted from GOAT v1 apps/web/src/composer-logic.ts:51-93.
 */
export function shouldSubmitComposerOnEnter(input: {
  readonly event: ComposerEnterEventLike;
  readonly sendShortcut: ComposerSendShortcut | undefined;
  readonly prompt: string;
  readonly macPlatform: boolean;
  readonly inMultilineBlock?: boolean;
}): boolean {
  return resolveComposerEnterSubmission({ ...input, isRunning: false }) !== null;
}

const MARK_ORDER = ["strike", "bold", "italic", "code"] as const;
type RichMarkName = (typeof MARK_ORDER)[number];

const MARK_DELIMITERS: Readonly<Record<RichMarkName, string>> = {
  bold: "**",
  italic: "*",
  strike: "~~",
  code: "`",
};

function serializeInlineContent(parent: ProseMirrorNode, richText: boolean): string {
  const parts: string[] = [];
  parent.forEach((node) => {
    if (node.type.name === "hardBreak") {
      parts.push("\n");
      return;
    }
    if (node.isText) {
      const text = node.text ?? "";
      if (!richText || node.marks.length === 0) {
        parts.push(text);
        return;
      }
      const markNames = new Set(node.marks.map((m: ProseMirrorMark) => m.type.name));
      const active = MARK_ORDER.filter((name) => markNames.has(name));
      if (active.length === 0) {
        parts.push(text);
        return;
      }
      let wrapped = text;
      // Apply innermost (code) to outermost (strike)
      for (const name of active.slice().reverse()) {
        const delim = MARK_DELIMITERS[name];
        wrapped = `${delim}${wrapped}${delim}`;
      }
      parts.push(wrapped);
      return;
    }
    // Extensible hook for future W5-S2 inline atom nodes (e.g. @mentions, $skills, context chips)
    const source = node.attrs?.source ?? node.attrs?.raw;
    if (typeof source === "string") {
      parts.push(source);
      return;
    }
    parts.push(node.textContent);
  });
  return parts.join("");
}

function serializeListNode(
  node: ProseMirrorNode,
  richText: boolean,
  ordered: boolean,
  indent: string,
): string {
  const start = ordered && typeof node.attrs?.start === "number" ? node.attrs.start : 1;
  const lines: string[] = [];
  let itemIndex = 0;
  node.forEach((item) => {
    const marker = ordered ? `${start + itemIndex}. ` : "- ";
    const childIndent = `${indent}${" ".repeat(marker.length)}`;
    const parts: string[] = [];
    item.forEach((child, _offset, childIdx) => {
      if (child.type.name === "bulletList") {
        parts.push(serializeListNode(child, richText, false, childIndent));
      } else if (child.type.name === "orderedList") {
        parts.push(serializeListNode(child, richText, true, childIndent));
      } else if (child.type.name === "paragraph") {
        const text = serializeInlineContent(child, richText);
        if (childIdx === 0) {
          parts.push(`${indent}${marker}${text}`);
        } else {
          parts.push(`${childIndent}${text}`);
        }
      } else {
        const serialized = serializeBlockNode(child, richText);
        parts.push(
          serialized
            .split("\n")
            .map((line, i) => (childIdx === 0 && i === 0 ? `${indent}${marker}${line}` : `${childIndent}${line}`))
            .join("\n"),
        );
      }
    });
    if (parts.length === 0) {
      parts.push(`${indent}${marker}`);
    }
    lines.push(parts.join("\n"));
    itemIndex += 1;
  });
  return lines.join("\n");
}

function serializeBlockNode(node: ProseMirrorNode, richText: boolean): string {
  switch (node.type.name) {
    case "paragraph":
      return serializeInlineContent(node, richText);
    case "heading": {
      const level = Math.max(1, Math.min(6, Number(node.attrs?.level ?? 1)));
      return `${"#".repeat(level)} ${serializeInlineContent(node, richText)}`;
    }
    case "blockquote": {
      const inner: string[] = [];
      node.forEach((child) => {
        inner.push(serializeBlockNode(child, richText));
      });
      return inner
        .join("\n")
        .split("\n")
        .map((line) => (line.length > 0 ? `> ${line}` : ">"))
        .join("\n");
    }
    case "codeBlock": {
      const lang = typeof node.attrs?.language === "string" ? node.attrs.language : "";
      const code = node.textContent;
      const fence = code.includes("```") ? "````" : "```";
      return `${fence}${lang}\n${code}\n${fence}`;
    }
    case "bulletList":
      return serializeListNode(node, richText, false, "");
    case "orderedList":
      return serializeListNode(node, richText, true, "");
    case "horizontalRule":
      return "---";
    default:
      return node.textContent;
  }
}

/** Serializes a TipTap/ProseMirror document back into clean Markdown (or plain text when richText=false). */
export function serializeComposerDoc(doc: ProseMirrorNode, richText: boolean): string {
  const blocks: string[] = [];
  doc.forEach((node) => {
    blocks.push(serializeBlockNode(node, richText));
  });
  return blocks.join("\n");
}

// Inline markdown tokenizer for converting stored markdown into TipTap JSON inline nodes.
const INLINE_CODE_PATTERN = /(`[^`\n]+`)/g;
const INLINE_EMPHASIS_PATTERN =
  /(\*\*[^*\n]+?\*\*|~~[^~\n]+?~~|\*(?!\s)[^*\n]+?(?<!\s)\*)/g;

// Inline chip token patterns (never emit or parse `goat-context://` URIs):
// 1. Markdown links (guarded against `![...]` images): [Thread: <title>](thread:<id>), [basename](relative/path)
//    Note: ordinary HTTP(S) links `[label](https?://...)` stay editable plain text on Markdown re-hydration.
// 2. Model mentions: model:<instanceId>/<modelSlug>
// 3. Skill mentions: $goat:<folder> or message-invocable built-ins ($goat-discipline, $goat-docs) ONLY
const INLINE_CHIP_PATTERN =
  /(?<!!)\[((?:\\.|[^\]\n])+?)\]\(([^\s)\n]+)\)|(?:^|[\s(["'])(model:([A-Za-z0-9._-]+)\/([A-Za-z0-9._:@-]+))(?=$|[\s.,;:!?)}\]"'])|(?:^|[\s(["'])(\$([A-Za-z0-9][A-Za-z0-9._:-]*))(?=$|[\s.,;:!?)}\]"'])/g;

function parseEmphasisToJson(text: string, richText: boolean): JSONContent[] {
  if (text.length === 0) return [];
  if (!richText) {
    return [{ type: "text", text }];
  }
  const nodes: JSONContent[] = [];
  let cursor = 0;
  INLINE_EMPHASIS_PATTERN.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = INLINE_EMPHASIS_PATTERN.exec(text)) !== null) {
    if (match.index > cursor) {
      nodes.push({ type: "text", text: text.slice(cursor, match.index) });
    }
    const token = match[0];
    if (token.startsWith("**") && token.endsWith("**")) {
      nodes.push({ type: "text", text: token.slice(2, -2), marks: [{ type: "bold" }] });
    } else if (token.startsWith("~~") && token.endsWith("~~")) {
      nodes.push({ type: "text", text: token.slice(2, -2), marks: [{ type: "strike" }] });
    } else if (token.startsWith("*") && token.endsWith("*")) {
      nodes.push({ type: "text", text: token.slice(1, -1), marks: [{ type: "italic" }] });
    } else {
      nodes.push({ type: "text", text: token });
    }
    cursor = match.index + token.length;
  }
  if (cursor < text.length) {
    nodes.push({ type: "text", text: text.slice(cursor) });
  }
  return nodes;
}

function tryChipFromMarkdownLink(
  rawLabel: string,
  href: string,
  fullMatch: string,
  tabRecords?: ReadonlyArray<ComposerContextRecord>,
  pullRequestChips?: ReadonlyArray<TabChipAttrs>,
): JSONContent | null {
  if (href.startsWith("goat-context://")) return null;
  // Turn capability chip: [@Browser](capability:browser) or [@Computer](capability:computer-use)
  if (href === "capability:browser" && rawLabel === "@Browser") {
    return {
      type: "composer-capability",
      attrs: createCapabilityChipAttrs("browser"),
    };
  }
  if (href === "capability:computer-use" && rawLabel === "@Computer") {
    return {
      type: "composer-capability",
      attrs: createCapabilityChipAttrs("computer-use"),
    };
  }
  if (href === "capability:phone" && rawLabel === "@Phone") {
    return {
      type: "composer-capability",
      attrs: createCapabilityChipAttrs("phone"),
    };
  }
  // Thread chip: [Thread: <title>](thread:<id>) or [Thread: <title>](thread:<host>:<id>)
  if (href.startsWith("thread:") && /^Thread:\s+/.test(rawLabel)) {
    const rest = href.slice("thread:".length);
    if (rest.length > 0) {
      const colonIdx = rest.indexOf(":");
      const rawHost = colonIdx > 0 ? safeDecodeURIComponent(rest.slice(0, colonIdx)).trim() : "";
      const rawId = colonIdx > 0 ? rest.slice(colonIdx + 1) : rest;
      if (rawId.length > 0) {
        const host = rawHost && rawHost !== GOAT2_ENVIRONMENT_ID ? rawHost : undefined;
        const threadId = safeDecodeURIComponent(rawId);
        const title = unescapeReadableLinkLabel(rawLabel.replace(/^Thread:\s+/, ""));
        const savedThread = host
          ? tabRecords?.find(
              (record): record is Extract<ComposerContextRecord, { readonly kind: "thread" }> =>
                record.kind === "thread" &&
                record.threadId === threadId &&
                record.machine?.nodeId === host,
            )
          : undefined;
        const machineName = host ? savedThread?.machine?.name || host : undefined;
        return {
          type: "composer-thread",
          attrs: {
            threadId,
            ...(host ? { host } : {}),
            ...(machineName ? { machineName } : {}),
            title,
            source: fullMatch,
          },
        };
      }
    }
  }
  // Computer Use app / window chip: [@Name](app:<bundleId>) or [@Name · WindowTitle](app:<bundleId>:<windowId>)
  if (href.startsWith("app:") && rawLabel.startsWith("@")) {
    const rest = href.slice("app:".length);
    if (rest.length > 0) {
      const colonIdx = rest.indexOf(":");
      const bundleId = safeDecodeURIComponent(colonIdx >= 0 ? rest.slice(0, colonIdx) : rest);
      const windowId = colonIdx >= 0 ? safeDecodeURIComponent(rest.slice(colonIdx + 1)) : "";
      const decodedLabel = unescapeReadableLinkLabel(rawLabel.slice(1));
      const sepIdx = windowId ? decodedLabel.indexOf(" · ") : -1;
      const name = sepIdx >= 0 ? decodedLabel.slice(0, sepIdx) : decodedLabel;
      const windowTitle = sepIdx >= 0 ? decodedLabel.slice(sepIdx + 3) : "";
      return {
        type: "composer-app",
        attrs: {
          bundleId,
          name: name || bundleId,
          windowId,
          windowTitle,
          label: decodedLabel || bundleId,
          source: fullMatch,
        },
      };
    }
  }
  const pr = pullRequestChips?.find((chip) => chip.source === fullMatch && chip.isPullRequest);
  if (pr) return { type: "composer-tab", attrs: { ...pr } };
  // Saved @tab chip rehydration when matching structured sidecar tabRecords exist (preserves tabId & mentionId).
  const matchedTab = matchTabRecordForMarkdownLink(rawLabel, href, fullMatch, tabRecords);
  if (matchedTab) {
    const decodedTitle = unescapeReadableLinkLabel(rawLabel);
    return {
      type: "composer-tab",
      attrs: {
        tabId: matchedTab.tabId,
        title: decodedTitle || matchedTab.title || matchedTab.url || "Browser tab",
        url: matchedTab.url ?? href,
        source: fullMatch,
        isPullRequest: false,
        mentionId: matchedTab.mentionId,
      },
    };
  }
  // Ordinary HTTP(S) Markdown links stay editable text on re-hydration rather than hijacking into composer-tab chips.
  if (/^https?:\/\//i.test(href)) {
    return null;
  }
  // File / folder mention chip: [basename](relative/path)
  const parsedFile = parseMarkdownFileLink(href);
  if (parsedFile) {
    const decodedLabel = unescapeReadableLinkLabel(rawLabel);
    if (isMarkdownFileLinkLabel(decodedLabel, href)) {
      const path = composerFileLinkPath(href, parsedFile.path);
      const pathKind = href.endsWith("/") ? "directory" : "file";
      return {
        type: "composer-mention",
        attrs: { path, pathKind, label: decodedLabel, source: fullMatch },
      };
    }
  }
  return null;
}

function parseNonCodeSegment(
  text: string,
  richText: boolean,
  parseChips: boolean,
  tabRecords?: ReadonlyArray<ComposerContextRecord>,
  preserved?: ParseMarkdownOptions,
): JSONContent[] {
  if (text.length === 0) return [];
  if (!parseChips) {
    return parseEmphasisToJson(text, richText);
  }
  const nodes: JSONContent[] = [];
  let cursor = 0;
  INLINE_CHIP_PATTERN.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = INLINE_CHIP_PATTERN.exec(text)) !== null) {
    const full = match[0];
    const linkLabel = match[1];
    const linkHref = match[2];
    const modelSource = match[3];
    const modelInstanceId = match[4];
    const modelSlug = match[5];
    const skillSource = match[6];
    const skillName = match[7];

    if (linkLabel !== undefined && linkHref !== undefined) {
      // Never convert Markdown image syntax `![alt](path)` into `!` + chip.
      if (match.index > 0 && text[match.index - 1] === "!") {
        continue;
      }
      const chip = tryChipFromMarkdownLink(linkLabel, linkHref, full, tabRecords, preserved?.pullRequestChips);
      if (chip) {
        if (match.index > cursor) {
          nodes.push(...parseEmphasisToJson(text.slice(cursor, match.index), richText));
        }
        nodes.push(chip);
        cursor = match.index + full.length;
      }
      continue;
    }

    if (modelSource !== undefined && modelInstanceId !== undefined && modelSlug !== undefined) {
      const tokenOffset = full.length - modelSource.length;
      const tokenStart = match.index + tokenOffset;
      if (tokenStart > cursor) {
        nodes.push(...parseEmphasisToJson(text.slice(cursor, tokenStart), richText));
      }
      nodes.push({
        type: "composer-model",
        attrs: {
          instanceId: modelInstanceId,
          model: modelSlug,
          label: modelSlug,
          source: modelSource,
        },
      });
      cursor = tokenStart + modelSource.length;
      continue;
    }

    if (skillSource !== undefined && skillName !== undefined) {
      const savedSkill = preserved?.skillChips?.find((chip) => chip.source === skillSource && chip.name === skillName);
      if (!savedSkill && !/^(?:goat:[A-Za-z0-9][A-Za-z0-9._-]*|goat-discipline|goat-docs)$/.test(skillName)) continue;
      const tokenOffset = full.length - skillSource.length;
      const tokenStart = match.index + tokenOffset;
      if (tokenStart > cursor) {
        nodes.push(...parseEmphasisToJson(text.slice(cursor, tokenStart), richText));
      }
      nodes.push({
        type: "composer-skill",
        attrs: {
          name: skillName,
          label: savedSkill?.label ?? skillName,
          source: skillSource,
        },
      });
      cursor = tokenStart + skillSource.length;
    }
  }
  if (cursor < text.length) {
    nodes.push(...parseEmphasisToJson(text.slice(cursor), richText));
  }
  return nodes;
}

function parseInlineMarkdownToJson(
  text: string,
  richText: boolean,
  parseChips = false,
  tabRecords?: ReadonlyArray<ComposerContextRecord>,
  preserved?: ParseMarkdownOptions,
): JSONContent[] {
  if (text.length === 0) return [];
  if (!richText && !parseChips) {
    return [{ type: "text", text }];
  }
  const nodes: JSONContent[] = [];
  let cursor = 0;
  INLINE_CODE_PATTERN.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = INLINE_CODE_PATTERN.exec(text)) !== null) {
    if (match.index > cursor) {
      nodes.push(
        ...parseNonCodeSegment(text.slice(cursor, match.index), richText, parseChips, tabRecords, preserved),
      );
    }
    const token = match[0];
    if (richText) {
      nodes.push({ type: "text", text: token.slice(1, -1), marks: [{ type: "code" }] });
    } else {
      // In plain-text mode, preserve inline code spans verbatim without converting contents into chips.
      nodes.push({ type: "text", text: token });
    }
    cursor = match.index + token.length;
  }
  if (cursor < text.length) {
    nodes.push(...parseNonCodeSegment(text.slice(cursor), richText, parseChips, tabRecords, preserved));
  }
  return nodes;
}

function paragraphNode(
  text: string,
  richText: boolean,
  parseChips: boolean,
  tabRecords?: ReadonlyArray<ComposerContextRecord>,
  preserved?: ParseMarkdownOptions,
): JSONContent {
  const content = parseInlineMarkdownToJson(text, richText, parseChips, tabRecords, preserved);
  return content.length > 0 ? { type: "paragraph", content } : { type: "paragraph" };
}

function plainTextParagraphNode(text: string): JSONContent {
  return text.length > 0 ? { type: "paragraph", content: [{ type: "text", text }] } : { type: "paragraph" };
}

export interface ParseMarkdownOptions {
  /** Parse serialized composer inline chip tokens into TipTap chip nodes (requires COMPOSER_CHIP_EXTENSIONS). */
  readonly parseChips?: boolean;
  /** Optional saved structured tab records used to rehydrate `[title](url)` back into `composer-tab` nodes. */
  readonly tabRecords?: ReadonlyArray<ComposerContextRecord>;
  readonly pullRequestChips?: ReadonlyArray<TabChipAttrs>;
  readonly skillChips?: ReadonlyArray<SkillChipAttrs>;
}

/**
 * Parses a Markdown (or plain-text) string into TipTap JSONContent for hydrating the editor
 * from persisted drafts, quote-replies, history recall, or prompt stash restores.
 */
export function parseMarkdownToTiptapContent(
  markdown: string,
  richText: boolean,
  options?: ParseMarkdownOptions,
): JSONContent {
  const parseChips = options?.parseChips ?? false;
  const tabRecords = options?.tabRecords;
  const normalized = markdown.replace(/\r\n?/g, "\n");
  if (normalized.length === 0) {
    return { type: "doc", content: [{ type: "paragraph" }] };
  }
  const lines = normalized.split("\n");
  if (!richText) {
    if (!parseChips) {
      return {
        type: "doc",
        content: lines.map((line) => plainTextParagraphNode(line)),
      };
    }
    // Even in plain-text mode, skip fenced code blocks so code tokens never become inline chips.
    const plainBlocks: JSONContent[] = [];
    let idx = 0;
    while (idx < lines.length) {
      const line = lines[idx];
      if (line === undefined) break;
      const fenceMatch = /^(`{3,})([\w.+-]*)\s*$/.exec(line);
      if (fenceMatch) {
        const [, fence] = fenceMatch;
        const openIndex = idx;
        const closeIndex = lines.findIndex((candidate, j) => j > openIndex && candidate.trim() === fence);
        if (closeIndex !== -1) {
          for (const fencedLine of lines.slice(idx, closeIndex + 1)) {
            plainBlocks.push(plainTextParagraphNode(fencedLine));
          }
          idx = closeIndex + 1;
          continue;
        }
      }
      plainBlocks.push(paragraphNode(line, false, true, tabRecords, options));
      idx += 1;
    }
    return {
      type: "doc",
      content: plainBlocks,
    };
  }

  const blocks: JSONContent[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    if (line === undefined) break;

    // Fenced code block
    const fenceMatch = /^(`{3,})([\w.+-]*)\s*$/.exec(line);
    if (fenceMatch) {
      const [, fence, languageMatch] = fenceMatch;
      const language = languageMatch || null;
      const openIndex = i;
      const closeIndex = lines.findIndex((candidate, j) => j > openIndex && candidate.trim() === fence);
      if (closeIndex !== -1) {
        const code = lines.slice(i + 1, closeIndex).join("\n");
        blocks.push({
          type: "codeBlock",
          attrs: language ? { language } : {},
          ...(code.length > 0 ? { content: [{ type: "text", text: code }] } : {}),
        });
        i = closeIndex + 1;
        continue;
      }
    }

    // Horizontal rule
    if (/^(?:---|\*\*\*|___)\s*$/.test(line)) {
      blocks.push({ type: "horizontalRule" });
      i += 1;
      continue;
    }

    // Heading
    const headingMatch = /^(#{1,6}) (.*)$/.exec(line);
    if (headingMatch) {
      const [, hashes = "", headingText = ""] = headingMatch;
      const level = hashes.length;
      const content = parseInlineMarkdownToJson(headingText, true, parseChips, tabRecords, options);
      blocks.push({
        type: "heading",
        attrs: { level },
        ...(content.length > 0 ? { content } : {}),
      });
      i += 1;
      continue;
    }

    // Blockquote (consecutive lines starting with >)
    if (/^>(?: |$)/.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length) {
        const quoteLine = lines[i];
        if (quoteLine === undefined || !/^>(?: |$)/.test(quoteLine)) break;
        quoteLines.push(quoteLine.replace(/^> ?/, ""));
        i += 1;
      }
      blocks.push({
        type: "blockquote",
        content: quoteLines.map((qLine) => paragraphNode(qLine, true, parseChips, tabRecords, options)),
      });
      continue;
    }

    // Bullet list
    if (/^[-*+] /.test(line)) {
      const items: JSONContent[] = [];
      while (i < lines.length) {
        const itemLine = lines[i];
        if (itemLine === undefined || !/^[-*+] /.test(itemLine)) break;
        const itemText = itemLine.replace(/^[-*+] /, "");
        items.push({ type: "listItem", content: [paragraphNode(itemText, true, parseChips, tabRecords, options)] });
        i += 1;
      }
      blocks.push({ type: "bulletList", content: items });
      continue;
    }

    // Ordered list
    const orderedFirst = /^(\d+)\. (.*)$/.exec(line);
    if (orderedFirst) {
      const start = Number(orderedFirst[1]);
      const items: JSONContent[] = [];
      while (i < lines.length) {
        const m = /^(\d+)\. (.*)$/.exec(lines[i] ?? "");
        if (!m) break;
        const [, , itemText = ""] = m;
        items.push({ type: "listItem", content: [paragraphNode(itemText, true, parseChips, tabRecords, options)] });
        i += 1;
      }
      blocks.push({ type: "orderedList", attrs: { start }, content: items });
      continue;
    }

    blocks.push(paragraphNode(line, true, parseChips, tabRecords, options));
    i += 1;
  }

  return {
    type: "doc",
    content: blocks.length > 0 ? blocks : [{ type: "paragraph" }],
  };
}

/**
 * Checks whether the caret sits on the first visual line ("start") or last visual line ("end")
 * of the ProseMirror editor so ArrowUp / ArrowDown can navigate prompt history without hijacking
 * normal multi-line caret movement.
 * Works cleanly in both real browsers (using visual coordinates when available) and jsdom.
 */
export function isCaretAtVisualEdge(view: EditorView, edge: "start" | "end"): boolean {
  const { selection, doc } = view.state;
  if (!selection.empty) return false;
  const pos = selection.from;

  if (doc.textContent.length === 0) return true;

  // Determine the first and last textblock positions in the document.
  let firstBlockStart = -1;
  let firstBlockEnd = -1;
  let lastBlockStart = -1;
  let lastBlockEnd = -1;
  doc.descendants((node, nodePos) => {
    if (node.isTextblock) {
      const start = nodePos + 1;
      const end = nodePos + 1 + node.content.size;
      if (firstBlockStart === -1) {
        firstBlockStart = start;
        firstBlockEnd = end;
      }
      lastBlockStart = start;
      lastBlockEnd = end;
      return false;
    }
    return true;
  });

  if (firstBlockStart === -1) return true;

  if (edge === "start") {
    if (pos < firstBlockStart || pos > firstBlockEnd) return false;
    // Check for embedded hardBreaks or newlines before the caret inside the first block.
    const textBefore = doc.textBetween(firstBlockStart, pos, "\n", "\n");
    if (textBefore.includes("\n")) return false;
    // In real browsers with layout, verify wrapped-line visual top matches the first char's top.
    try {
      const caretRect = view.coordsAtPos(pos);
      const startRect = view.coordsAtPos(firstBlockStart);
      if (caretRect.bottom > caretRect.top && startRect.bottom > startRect.top) {
        return Math.abs(caretRect.top - startRect.top) <= 4;
      }
    } catch {
      // jsdom or detached view falls back to structural check above.
    }
    return true;
  }

  // edge === "end"
  if (pos < lastBlockStart || pos > lastBlockEnd) return false;
  const textAfter = doc.textBetween(pos, lastBlockEnd, "\n", "\n");
  if (textAfter.includes("\n")) return false;
  try {
    const caretRect = view.coordsAtPos(pos);
    const endRect = view.coordsAtPos(lastBlockEnd);
    if (caretRect.bottom > caretRect.top && endRect.bottom > endRect.top) {
      return Math.abs(caretRect.bottom - endRect.bottom) <= 4;
    }
  } catch {
    // jsdom or detached view falls back to structural check above.
  }
  return true;
}
