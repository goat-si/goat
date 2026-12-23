import { useWebT } from "../i18n/index.ts";
// Inline TipTap atom chip extensions for GOAT 2's composer (W5-S2):
// - composer-mention (@ files & folders) -> [basename](relative/path)
// - composer-skill ($ skills) -> $goat:<folder> or $<builtin-name>
// - composer-model (@ models) -> model:<instanceId>/<modelSlug>
// - composer-tab (@ open browser tabs) -> [title](url)
// - composer-thread (@ threads) -> [Thread: <title>](thread:<id>)
// - composer-bot (@ bots) -> [Bot: <name>](thread:<session thread id>)
//
// Reuses lifted read-only apps/web/src/components/ContextChip.tsx and composerInlineChip.ts.
// Adapted from GOAT v1 apps/web/src/components/composerMentionNode.tsx and ComposerPromptEditorTiptap.tsx
// (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
//
// CRITICAL SERIALIZATION GUARDRAIL: SendInput carries `text: string` only.
// These chips NEVER serialize opaque `goat-context://v1/...` URIs.
import { Extension, Node, type AnyExtension } from "@tiptap/core";
import { NodeViewWrapper, ReactNodeViewRenderer, type NodeViewProps } from "@tiptap/react";
import { ContextChip, ContextChipLabel } from "../components/ContextChip.tsx";
import { SKILL_CHIP_ICON_SVG } from "../components/composerInlineChip.ts";
import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../components/icons/SurfaceUseIcons.tsx";
import {
  CpuIcon,
  FileIcon,
  FolderIcon,
  GlobeIcon,
  MessagesSquareIcon,
  XIcon,
} from "../components/solar";
import { serializeComposerFileLink } from "@goat2/client/composer-trigger";
import { cn } from "../lib/utils";
import type { MachineRef } from "@goat2/contracts-rs";
import { buildNativeAppIconRef, NativeAppLogo } from "../assets/NativeAppLogo.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { BotIdentityFace } from "../face/BotIdentityFace.tsx";
import { useBotOfThread } from "../host/botIdentity.ts";
import { escapeReadableLinkLabel, formatTabChipMarkdown } from "./composerChipLinks.ts";

export const COMPOSER_CHIP_NODE_NAMES = [
  "composer-mention",
  "composer-skill",
  "composer-model",
  "composer-tab",
  "composer-thread",
  "composer-bot",
  "composer-app",
  "composer-capability",
] as const;

export type ComposerChipNodeName = (typeof COMPOSER_CHIP_NODE_NAMES)[number];

const CHIP_NODE_NAME_SET: ReadonlySet<string> = new Set(COMPOSER_CHIP_NODE_NAMES);

export function isComposerChipNodeName(name: string): name is ComposerChipNodeName {
  return CHIP_NODE_NAME_SET.has(name);
}

/** Basename helper that strips trailing slashes so folders display their folder name cleanly. */
export function basenameForChipPath(path: string): string {
  const trimmed = path.replace(/[/\\]+$/, "");
  if (trimmed.length === 0) return path;
  const sep = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return sep >= 0 ? trimmed.slice(sep + 1) : trimmed;
}

export interface MentionChipAttrs {
  readonly path: string;
  readonly pathKind: "file" | "directory";
  readonly label: string;
  readonly source: string;
}

export interface SkillChipAttrs {
  readonly name: string;
  readonly label: string;
  readonly source: string;
}

export interface ModelChipAttrs {
  readonly instanceId: string;
  readonly model: string;
  readonly label: string;
  readonly source: string;
}

export interface TabChipAttrs {
  readonly tabId: string;
  readonly title: string;
  readonly url: string;
  readonly source: string;
  readonly isPullRequest?: boolean;
  readonly mentionId?: string;
}

export interface ThreadChipAttrs {
  readonly threadId: string;
  readonly host?: string | undefined;
  readonly machineName?: string | undefined;
  readonly title: string;
  readonly source: string;
}

export interface BotChipAttrs {
  readonly botId: string;
  /** The bot's session thread: what the sent message and its context record refer to. */
  readonly threadId: string;
  readonly name: string;
  readonly source: string;
}

export interface AppChipAttrs {
  readonly bundleId: string;
  readonly name: string;
  readonly bundlePath?: string | undefined;
  readonly iconUrl?: string | undefined;
  readonly windowId: string;
  readonly windowTitle: string;
  readonly label: string;
  readonly source: string;
}

export type ComposerCapabilitySlug = "browser" | "computer-use" | "phone";

export interface CapabilityChipAttrs {
  readonly capability: ComposerCapabilitySlug;
  readonly contextId: "capability_browser" | "capability_computer-use" | "capability_phone";
  readonly label: "Browser" | "Computer" | "Phone";
  readonly source: string;
}

export type ComposerChipInsertion =
  | { readonly type: "composer-mention"; readonly attrs: MentionChipAttrs }
  | { readonly type: "composer-skill"; readonly attrs: SkillChipAttrs }
  | { readonly type: "composer-model"; readonly attrs: ModelChipAttrs }
  | { readonly type: "composer-tab"; readonly attrs: TabChipAttrs }
  | { readonly type: "composer-thread"; readonly attrs: ThreadChipAttrs }
  | { readonly type: "composer-bot"; readonly attrs: BotChipAttrs }
  | { readonly type: "composer-app"; readonly attrs: AppChipAttrs }
  | { readonly type: "composer-capability"; readonly attrs: CapabilityChipAttrs };

export function createMentionChipAttrs(
  rawPath: string,
  pathKind: "file" | "directory" = "file",
): MentionChipAttrs {
  const normalizedPath = rawPath.replace(/[/\\]+$/, "") || rawPath;
  const label = basenameForChipPath(normalizedPath);
  return {
    path: normalizedPath,
    pathKind,
    label,
    source: serializeComposerFileLink(normalizedPath),
  };
}

export function createSkillChipAttrs(name: string, label?: string): SkillChipAttrs {
  const cleanName = name.startsWith("$") ? name.slice(1) : name;
  return {
    name: cleanName,
    label: label && label.trim().length > 0 ? label.trim() : cleanName,
    source: `$${cleanName}`,
  };
}

export function createModelChipAttrs(
  instanceId: string,
  model: string,
  label?: string,
): ModelChipAttrs {
  return {
    instanceId,
    model,
    label: label && label.trim().length > 0 ? label.trim() : model,
    source: `model:${instanceId}/${model}`,
  };
}

export function createTabChipAttrs(
  tabId: string,
  title: string,
  url: string,
  options?: { readonly isPullRequest?: boolean; readonly mentionId?: string },
): TabChipAttrs {
  const displayTitle = title.trim().length > 0 ? title.trim() : url.trim() || "Browser tab";
  return {
    tabId,
    title: displayTitle,
    url: url.trim(),
    source: formatTabChipMarkdown(displayTitle, url),
    ...(options?.isPullRequest ? { isPullRequest: true } : {}),
    ...(options?.mentionId ? { mentionId: options.mentionId } : {}),
  };
}

function normalizeRemoteHost(host: string | null | undefined): string | undefined {
  const clean = host?.trim();
  return clean && clean !== GOAT2_ENVIRONMENT_ID ? clean : undefined;
}

export function formatThreadChipMarkdown(
  threadId: string,
  title: string,
  host?: string | null,
): string {
  const displayTitle = title.trim().length > 0 ? title.trim() : threadId;
  const safeTitle = escapeReadableLinkLabel(displayTitle);
  const safeId = encodeURIComponent(threadId.trim());
  const remoteHost = normalizeRemoteHost(host);
  return remoteHost
    ? `[Thread: ${safeTitle}](thread:${encodeURIComponent(remoteHost)}:${safeId})`
    : `[Thread: ${safeTitle}](thread:${safeId})`;
}

export function createThreadChipAttrs(
  threadId: string,
  title: string,
  machineOrHost?: MachineRef | string | null,
): ThreadChipAttrs {
  const displayTitle = title.trim().length > 0 ? title.trim() : threadId;
  const rawHost = typeof machineOrHost === "string" ? machineOrHost : machineOrHost?.nodeId;
  const remoteHost = normalizeRemoteHost(rawHost);
  const rawMachineName =
    typeof machineOrHost === "object" && machineOrHost !== null ? machineOrHost.name.trim() : "";
  const machineName = remoteHost ? rawMachineName || remoteHost : undefined;
  return {
    threadId: threadId.trim(),
    ...(remoteHost ? { host: remoteHost } : {}),
    ...(machineName ? { machineName } : {}),
    title: displayTitle,
    source: formatThreadChipMarkdown(threadId, displayTitle, remoteHost),
  };
}

export function createBotChipAttrs(bot: { readonly botId: string; readonly threadId: string; readonly name: string }): BotChipAttrs {
  const threadId = bot.threadId.trim();
  const name = bot.name.trim() || bot.botId;
  return {
    botId: bot.botId,
    threadId,
    name,
    source: `[Bot: ${escapeReadableLinkLabel(name)}](thread:${encodeURIComponent(threadId)})`,
  };
}

export function formatAppChipMarkdown(
  bundleId: string,
  name: string,
  window?: { readonly windowId: string; readonly title: string } | null,
): string {
  const cleanBundle = encodeURIComponent(bundleId.trim());
  const displayName = name.trim() || bundleId.trim();
  if (window && window.windowId.trim().length > 0) {
    const cleanWinId = encodeURIComponent(window.windowId.trim());
    const winTitle = window.title.trim() || window.windowId.trim();
    const safeLabel = escapeReadableLinkLabel(`${displayName} · ${winTitle}`);
    return `[@${safeLabel}](app:${cleanBundle}:${cleanWinId})`;
  }
  const safeName = escapeReadableLinkLabel(displayName);
  return `[@${safeName}](app:${cleanBundle})`;
}

export function createAppChipAttrs(
  bundleId: string,
  name: string,
  window?: { readonly windowId: string; readonly title: string } | null,
  icon?: { readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined } | null,
): AppChipAttrs {
  const cleanName = name.trim() || bundleId.trim();
  const windowId = window?.windowId?.trim() ?? "";
  const windowTitle = window?.title?.trim() ?? "";
  const label = windowId && windowTitle ? `${cleanName} · ${windowTitle}` : cleanName;
  const bundlePath = icon?.bundlePath?.trim() || undefined;
  const iconUrl = icon?.iconUrl?.trim() || undefined;
  return {
    bundleId: bundleId.trim(),
    name: cleanName,
    ...(bundlePath !== undefined ? { bundlePath } : {}),
    ...(iconUrl !== undefined ? { iconUrl } : {}),
    windowId,
    windowTitle,
    label,
    source: formatAppChipMarkdown(bundleId, cleanName, window),
  };
}

export function formatCapabilityChipMarkdown(capability: ComposerCapabilitySlug): string {
  if (capability === "browser") return "[@Browser](capability:browser)";
  if (capability === "phone") return "[@Phone](capability:phone)";
  return "[@Computer](capability:computer-use)";
}

export function createCapabilityChipAttrs(
  capability: ComposerCapabilitySlug,
): CapabilityChipAttrs {
  if (capability === "browser") {
    return {
      capability: "browser",
      contextId: "capability_browser",
      label: "Browser",
      source: formatCapabilityChipMarkdown("browser"),
    };
  }
  if (capability === "phone") {
    return {
      capability: "phone",
      contextId: "capability_phone",
      label: "Phone",
      source: formatCapabilityChipMarkdown("phone"),
    };
  }
  return {
    capability: "computer-use",
    contextId: "capability_computer-use",
    label: "Computer",
    source: formatCapabilityChipMarkdown("computer-use"),
  };
}

// The wrapper carries the selection ring and the click area, so it holds the chip's max width: an inline-flex box sizes
// to its child's full label otherwise (the child's percentage max width cannot resolve against it), leaving an empty
// ringed stretch after a cut title and pushing the typed text away (owner report 2026-12-07). With the max here the
// chip (max-w-full) and its truncating label fit the same box. 24rem matches the thread chip's own max.
const CHIP_WRAPPER_CLASS = "inline-flex max-w-[min(24rem,100%)] align-baseline mx-0.5 select-none";
const CHIP_SELECTED_CLASS = "rounded-xs ring-1 ring-ring";

function ComposerMentionNodeView({ node, selected }: NodeViewProps) {
  const path = String(node.attrs.path ?? "");
  const pathKind = node.attrs.pathKind === "directory" ? "directory" : "file";
  const label = String(node.attrs.label ?? "") || basenameForChipPath(path);
  const source = String(node.attrs.source ?? "");
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="mention"
      data-composer-chip-source={source}
    >
      <ContextChip
        kind="mention"
        dir="ltr"
        title={path}
        spellCheck={false}
        data-composer-mention-chip="true"
      >
        {pathKind === "directory" ? (
          <FolderIcon aria-hidden="true" />
        ) : (
          <FileIcon aria-hidden="true" />
        )}
        <ContextChipLabel>{label}</ContextChipLabel>
      </ContextChip>
    </NodeViewWrapper>
  );
}

function ComposerSkillNodeView({ node, selected }: NodeViewProps) {
  const name = String(node.attrs.name ?? "");
  const label = String(node.attrs.label ?? "") || name;
  const source = String(node.attrs.source ?? "");
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="skill"
      data-composer-chip-source={source}
    >
      <ContextChip
        kind="skill"
        dir="ltr"
        title={source || `$${name}`}
        spellCheck={false}
        data-composer-skill-chip="true"
      >
        <span
          aria-hidden="true"
          className="contents"
          dangerouslySetInnerHTML={{ __html: SKILL_CHIP_ICON_SVG }}
        />
        <ContextChipLabel>{label}</ContextChipLabel>
      </ContextChip>
    </NodeViewWrapper>
  );
}

function ComposerModelNodeView({ node, selected }: NodeViewProps) {
  const instanceId = String(node.attrs.instanceId ?? "");
  const model = String(node.attrs.model ?? "");
  const label = String(node.attrs.label ?? "") || model;
  const source = String(node.attrs.source ?? "");
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="model"
      data-composer-chip-source={source}
    >
      <ContextChip
        kind="neutral"
        dir="ltr"
        title={source || `model:${instanceId}/${model}`}
        spellCheck={false}
        data-composer-model-chip="true"
      >
        <CpuIcon aria-hidden="true" />
        <ContextChipLabel>{label}</ContextChipLabel>
      </ContextChip>
    </NodeViewWrapper>
  );
}

function ComposerTabNodeView({ node, selected }: NodeViewProps) {
  const title = String(node.attrs.title ?? "");
  const url = String(node.attrs.url ?? "");
  const source = String(node.attrs.source ?? "");
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="tab"
      data-composer-chip-source={source}
    >
      <ContextChip
        kind="neutral"
        dir="ltr"
        title={title && url && title !== url ? `${title}\n${url}` : url || title}
        spellCheck={false}
        data-composer-tab-chip="true"
      >
        <GlobeIcon aria-hidden="true" />
        <ContextChipLabel>{title || url}</ContextChipLabel>
      </ContextChip>
    </NodeViewWrapper>
  );
}

export function ComposerThreadNodeView({ node, selected, editor, deleteNode }: NodeViewProps) {
  const t = useWebT();
  const threadId = String(node.attrs.threadId ?? "");
  const host = String(node.attrs.host ?? "").trim();
  const machineName = String(node.attrs.machineName ?? "").trim();
  const title = String(node.attrs.title ?? "") || threadId;
  const source = String(node.attrs.source ?? "");
  const accessibleLabel = machineName
    ? `${t("composer.threadTitle", { title })} · ${machineName}`
    : t("composer.threadTitle", { title });
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="thread"
      data-composer-chip-source={source}
      data-composer-thread-host={host || undefined}
      data-composer-thread-machine-name={machineName || undefined}
    >
      <ContextChip
        kind="thread"
        dir="ltr"
        aria-label={accessibleLabel}
        spellCheck={false}
        data-composer-thread-chip="true"
        className={cn(selected && "ring-1 ring-ring")}
      >
        <MessagesSquareIcon aria-hidden="true" />
        <ContextChipLabel>{title}</ContextChipLabel>
        {machineName ? (
          <span
            data-composer-thread-machine=""
            className="shrink-0 text-[0.9em] text-muted-foreground"
          >
            · {machineName}
          </span>
        ) : null}
        {/* A pasted or picked thread comes off with one click as well as with Backspace. */}
        {editor?.isEditable === true ? (
          <button
            type="button"
            tabIndex={-1}
            aria-label={t("composer.removeThread", { title })}
            data-composer-thread-remove=""
            onMouseDown={(event) => event.preventDefault()}
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              deleteNode();
            }}
            className="-me-[0.15em] inline-flex size-[1.15em] shrink-0 cursor-pointer items-center justify-center rounded-[4px] text-muted-foreground hover:bg-foreground/10 hover:text-foreground hover:duration-0"
          >
            <XIcon aria-hidden="true" className="size-[0.85em]!" />
          </button>
        ) : null}
      </ContextChip>
    </NodeViewWrapper>
  );
}

/** A bot named in a message: its still face and name in the thread chip's frame. */
function ComposerBotNodeView({ node, selected, editor, deleteNode }: NodeViewProps) {
  const t = useWebT();
  const threadId = String(node.attrs.threadId ?? "");
  const bot = useBotOfThread(threadId || null, null);
  const name = bot?.name ?? (String(node.attrs.name ?? "") || threadId);
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="bot"
      data-composer-chip-source={String(node.attrs.source ?? "")}
    >
      <ContextChip kind="thread" dir="ltr" aria-label={t("composer.botChip", { name })} spellCheck={false} data-composer-bot-chip="true">
        {bot ? <BotIdentityFace bot={bot} size={14} /> : <MessagesSquareIcon aria-hidden="true" />}
        <ContextChipLabel>{name}</ContextChipLabel>
        {editor?.isEditable === true ? (
          <button
            type="button"
            tabIndex={-1}
            aria-label={t("composer.removeThread", { title: name })}
            onMouseDown={(event) => event.preventDefault()}
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              deleteNode();
            }}
            className="-me-[0.15em] inline-flex size-[1.15em] shrink-0 cursor-pointer items-center justify-center rounded-[4px] text-muted-foreground hover:bg-foreground/10 hover:text-foreground hover:duration-0"
          >
            <XIcon aria-hidden="true" className="size-[0.85em]!" />
          </button>
        ) : null}
      </ContextChip>
    </NodeViewWrapper>
  );
}

function ComposerAppNodeView({ node, selected }: NodeViewProps) {
  const bundleId = String(node.attrs.bundleId ?? "");
  const name = String(node.attrs.name ?? "") || bundleId;
  const bundlePath = String(node.attrs.bundlePath ?? "") || undefined;
  const iconUrl = String(node.attrs.iconUrl ?? "") || undefined;
  const windowTitle = String(node.attrs.windowTitle ?? "");
  const label = String(node.attrs.label ?? "") || (windowTitle ? `${name} · ${windowTitle}` : name);
  const source = String(node.attrs.source ?? "");
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="app"
      data-composer-chip-source={source}
    >
      <ContextChip
        kind="mention"
        dir="ltr"
        title={label}
        spellCheck={false}
        data-composer-app-chip="true"
        data-app-bundle-id={bundleId}
      >
        <NativeAppLogo
          app={buildNativeAppIconRef({ bundlePath, bundleId, name })}
          iconUrl={iconUrl}
          className="size-3.5 self-center"
          fallback={<ComputerUseIcon aria-hidden="true" />}
        />
        <ContextChipLabel>{label}</ContextChipLabel>
      </ContextChip>
    </NodeViewWrapper>
  );
}

function ComposerCapabilityNodeView({ node, selected }: NodeViewProps) {
  const t = useWebT();
  const capability: ComposerCapabilitySlug =
    node.attrs.capability === "computer-use"
      ? "computer-use"
      : node.attrs.capability === "phone"
        ? "phone"
        : "browser";
  const contextId =
    String(node.attrs.contextId ?? "") ||
    (capability === "browser"
      ? "capability_browser"
      : capability === "phone"
        ? "capability_phone"
        : "capability_computer-use");
  const label =
    String(node.attrs.label ?? "") ||
    (capability === "browser" ? "Browser" : capability === "phone" ? "Phone" : "Computer");
  const source = String(node.attrs.source ?? "") || formatCapabilityChipMarkdown(capability);
  const visibleLabel =
    label === "Browser"
      ? t("settings.skillsMcp.builtin.browser.label")
      : label === "Computer"
        ? t("composer.computer")
        : label === "Phone"
          ? t("composer.phone")
          : label;
  return (
    <NodeViewWrapper
      as="span"
      contentEditable={false}
      className={cn(CHIP_WRAPPER_CLASS, selected && CHIP_SELECTED_CLASS)}
      data-composer-chip="capability"
      data-composer-chip-source={source}
    >
      <ContextChip
        kind="capability"
        dir="ltr"
        spellCheck={false}
        data-composer-capability-chip="true"
        data-capability-id={contextId}
      >
        {capability === "browser" ? (
          <BrowserUseIcon aria-hidden="true" />
        ) : capability === "phone" ? (
          <PhoneUseIcon aria-hidden="true" />
        ) : (
          <ComputerUseIcon aria-hidden="true" />
        )}
        {/* A capability is not a person or file mention: icon + label, no '@' (v1 CapabilityContextChip.tsx:27-57). */}
        <ContextChipLabel>{visibleLabel}</ContextChipLabel>
      </ContextChip>
    </NodeViewWrapper>
  );
}

export const ComposerMentionExtension = Node.create({
  name: "composer-mention",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      path: { default: "" },
      pathKind: { default: "file" },
      label: { default: "" },
      source: { default: "" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-mention]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-mention": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerMentionNodeView);
  },
});

export const ComposerSkillExtension = Node.create({
  name: "composer-skill",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      name: { default: "" },
      label: { default: "" },
      source: { default: "" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-skill]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-skill": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerSkillNodeView);
  },
});

export const ComposerModelExtension = Node.create({
  name: "composer-model",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      instanceId: { default: "" },
      model: { default: "" },
      label: { default: "" },
      source: { default: "" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-model]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-model": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerModelNodeView);
  },
});

export const ComposerTabExtension = Node.create({
  name: "composer-tab",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      tabId: { default: "" },
      title: { default: "" },
      url: { default: "" },
      source: { default: "" },
      isPullRequest: { default: false },
      mentionId: { default: "" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-tab]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-tab": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerTabNodeView);
  },
});

export const ComposerThreadExtension = Node.create({
  name: "composer-thread",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      threadId: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-composer-thread-id") ?? el.getAttribute("threadId") ?? "",
        renderHTML: (attrs) => (attrs.threadId ? { "data-composer-thread-id": String(attrs.threadId) } : {}),
      },
      host: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-composer-thread-host") ?? el.getAttribute("host") ?? "",
        renderHTML: (attrs) => (attrs.host ? { "data-composer-thread-host": String(attrs.host) } : {}),
      },
      machineName: {
        default: "",
        parseHTML: (el) =>
          el.getAttribute("data-composer-thread-machine-name") ?? el.getAttribute("machineName") ?? "",
        renderHTML: (attrs) =>
          attrs.machineName ? { "data-composer-thread-machine-name": String(attrs.machineName) } : {},
      },
      title: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-composer-thread-title") ?? el.getAttribute("title") ?? "",
        renderHTML: (attrs) => (attrs.title ? { "data-composer-thread-title": String(attrs.title) } : {}),
      },
      source: {
        default: "",
        parseHTML: (el) => el.getAttribute("data-composer-chip-source") ?? el.getAttribute("source") ?? "",
        renderHTML: (attrs) => (attrs.source ? { "data-composer-chip-source": String(attrs.source) } : {}),
      },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-thread]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-thread": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerThreadNodeView);
  },
});

export const ComposerBotExtension = Node.create({
  name: "composer-bot",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      botId: { default: "" },
      threadId: { default: "" },
      name: { default: "" },
      source: { default: "" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-bot]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-bot": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerBotNodeView);
  },
});

export const ComposerAppExtension = Node.create({
  name: "composer-app",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      bundleId: { default: "" },
      name: { default: "" },
      // Never hydrate host paths or icon URLs from pasted HTML.
      bundlePath: { default: "", parseHTML: () => "" },
      iconUrl: { default: "", parseHTML: () => "" },
      windowId: { default: "" },
      windowTitle: { default: "" },
      label: { default: "" },
      source: { default: "" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-app]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-app": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerAppNodeView);
  },
});

export const ComposerCapabilityExtension = Node.create({
  name: "composer-capability",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      capability: { default: "browser" },
      contextId: { default: "capability_browser" },
      label: { default: "Browser" },
      source: { default: "[@Browser](capability:browser)" },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-composer-capability]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["span", { "data-composer-capability": "", ...HTMLAttributes }];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
  addNodeView() {
    return ReactNodeViewRenderer(ComposerCapabilityNodeView);
  },
});

/** Deletes an adjacent inline composer chip atom cleanly in a single Backspace / Delete keystroke. */
export const ComposerChipKeymapExtension = Extension.create({
  name: "composer-chip-keymap",
  addKeyboardShortcuts() {
    return {
      Backspace: ({ editor }) => {
        if (editor.isDestroyed) return false;
        const { selection } = editor.state;
        if (!selection.empty) return false;
        const { $from } = selection;
        const before = $from.nodeBefore;
        if (!before || !isComposerChipNodeName(before.type.name)) return false;
        const tr = editor.state.tr.delete($from.pos - before.nodeSize, $from.pos);
        editor.view.dispatch(tr);
        return true;
      },
      Delete: ({ editor }) => {
        if (editor.isDestroyed) return false;
        const { selection } = editor.state;
        if (!selection.empty) return false;
        const { $from } = selection;
        const after = $from.nodeAfter;
        if (!after || !isComposerChipNodeName(after.type.name)) return false;
        const tr = editor.state.tr.delete($from.pos, $from.pos + after.nodeSize);
        editor.view.dispatch(tr);
        return true;
      },
    };
  },
});

/** All W5-S2 inline chip extensions + single-keystroke Backspace/Delete keymap. */
export const COMPOSER_CHIP_EXTENSIONS: ReadonlyArray<AnyExtension> = [
  ComposerMentionExtension,
  ComposerSkillExtension,
  ComposerModelExtension,
  ComposerTabExtension,
  ComposerThreadExtension,
  ComposerBotExtension,
  ComposerAppExtension,
  ComposerCapabilityExtension,
  ComposerChipKeymapExtension,
];
