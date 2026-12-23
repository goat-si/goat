import { botMentionAliases } from "@goat2/client/bot-address";
import { cardProjectLabel } from "@goat2/contracts-rs";
import { webT, type WebLocale } from "../i18n/index.ts";
// Unified `@` mention assembly bridging GOAT 2's pure ranking & section engines with live composer sources:
// Skills + Computer Use Apps/Windows + Open Browser Tabs + Workspace Files + Threads + Models.
import type {
  BotFace,
  BotProfile,
  GlobalSkillEntry,
  MachineRef,
  ServerProviderEntry,
  ServerProviderModel,
  ThreadCard,
} from "@goat2/contracts-rs";
import { threadKeyParts } from "../host/threadIdentity.ts";
import type { PaletteThreadSearchMatch } from "../palette/search.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import type {
  ComposerSkillEntry,
  ComputerUseTargets,
  CuApp,
  MentionUsageMetadata,
  SkillSourceKind,
} from "./composerCatalogTypes.ts";
import {
  SECONDARY_WEIGHT_DESCRIPTION,
  SECONDARY_WEIGHT_PATH_OR_URL,
  type RankingCandidate,
} from "./mentionRanking.ts";
import {
  buildMentionSections,
  MENTION_SECTION_LABEL,
  parseMentionQuery,
  skillEntryToCandidate,
  type WindowCandidatePayload,
} from "./mentionSections.ts";
import {
  mergeCatalogAndProviderSkills,
  prepareSkillsForActiveHarness,
  rankSkillsTwoZone,
} from "./skillRanking.ts";
import { resolveModelShortName } from "./modelShortName";
import type { ServerProviderSkill } from "@goat2/contracts";
import type { Goat2BrowserTab } from "../previewStateStore.ts";
import { basenameForChipPath } from "./composerChipNodes.tsx";
import {
  buildSkillTriggerItems,
  skillItemIdForCatalogEntry,
  type ComposerSkillTriggerItem,
} from "./composerSkillSlashSources.ts";

export interface UnifiedCapabilityItem {
  readonly id: "capability_browser" | "capability_computer-use" | "capability_phone";
  readonly kind: "capability";
  readonly category: "Capabilities" | "Recent";
  readonly capability: "browser" | "computer-use" | "phone";
  readonly label: "Browser" | "Computer" | "Phone";
  readonly description: string;
}

export interface UnifiedBotItem {
  readonly id: string;
  readonly kind: "bot";
  readonly category: "Bots" | "Recent";
  readonly botId: string;
  /** The bot's session thread. */
  readonly threadId: string;
  readonly main: boolean;
  readonly face: BotFace;
  readonly label: string;
  readonly description: string;
}

export interface UnifiedPathItem {
  readonly id: string;
  readonly kind: "path";
  readonly category: "Files & folders" | "Recent";
  readonly path: string;
  readonly pathKind: "file" | "directory";
  readonly searchTarget?: ComposerPathSearchTarget | null | undefined;
  readonly label: string;
  readonly description: string;
}

export interface ComposerPathSearchTarget {
  readonly cwd: string;
  readonly query: string;
}

export interface UnifiedTabItem {
  readonly id: string;
  readonly kind: "tab";
  readonly category: "Open tabs" | "Recent";
  readonly tabId: string;
  readonly title: string;
  readonly url: string;
  readonly label: string;
  readonly description: string;
}

export interface UnifiedThreadItem {
  readonly id: string;
  readonly kind: "thread";
  readonly category: "Threads" | "Recent";
  readonly threadId: string;
  readonly host?: string | undefined;
  readonly machine?: MachineRef | undefined;
  readonly title: string;
  readonly label: string;
  readonly description: string;
}

export interface UnifiedModelItem {
  readonly id: string;
  readonly kind: "model";
  readonly category: "Models" | "Recent";
  readonly instanceId: string;
  readonly model: string;
  readonly driver: string;
  readonly label: string;
  readonly description: string;
}

export interface UnifiedAppItem {
  readonly id: string;
  readonly kind: "app";
  readonly category: "Apps" | "Recent";
  readonly bundleId: string;
  readonly name: string;
  readonly bundlePath?: string | undefined;
  readonly iconUrl?: string | undefined;
  readonly localizedName?: string | undefined;
  readonly running: boolean;
  readonly frontmostBeforeGoat?: boolean | undefined;
  readonly alwaysAllowed?: boolean | undefined;
  readonly label: string;
  readonly description: string;
}

export interface UnifiedWindowItem {
  readonly id: string;
  readonly kind: "window";
  readonly category: "Apps" | "Windows";
  readonly bundleId: string;
  readonly appName: string;
  readonly bundlePath?: string | undefined;
  readonly iconUrl?: string | undefined;
  readonly windowId: string;
  readonly windowTitle: string;
  readonly nested: boolean;
  readonly running: boolean;
  readonly label: string;
  readonly description: string;
}

export interface UnifiedCategoryItem {
  readonly id: string;
  readonly kind: "category";
  readonly category: "Categories";
  readonly prefix: "@skill:" | "@app:" | "@file:" | "@thread:" | "@tab:";
  readonly label: string;
  readonly description: string;
}

export interface UnifiedCuaNoticeItem {
  readonly id: string;
  readonly kind: "cua-notice";
  readonly category: "Apps";
  readonly reason: string;
  readonly settingsAction?: string | undefined;
  readonly label: string;
  readonly description: string;
}

export type UnifiedAtSkillItem = Omit<ComposerSkillTriggerItem, "category"> & {
  readonly category: ComposerSkillTriggerItem["category"] | "Recent";
};

export type UnifiedMentionItem =
  | UnifiedBotItem
  | UnifiedCapabilityItem
  | UnifiedPathItem
  | UnifiedTabItem
  | UnifiedThreadItem
  | UnifiedModelItem
  | UnifiedAppItem
  | UnifiedWindowItem
  | UnifiedCategoryItem
  | UnifiedCuaNoticeItem
  | UnifiedAtSkillItem;

type CandidatePayload =
  | { readonly itemType: "bot"; readonly item: UnifiedBotItem }
  | { readonly itemType: "capability"; readonly item: UnifiedCapabilityItem }
  | { readonly itemType: "path"; readonly item: UnifiedPathItem }
  | { readonly itemType: "tab"; readonly item: UnifiedTabItem }
  | { readonly itemType: "thread"; readonly item: UnifiedThreadItem }
  | { readonly itemType: "model"; readonly item: UnifiedModelItem }
  | { readonly itemType: "skill"; readonly item: UnifiedAtSkillItem }
  | CuApp;

const UNIFIED_CAPABILITY_CANDIDATES: ReadonlyArray<{
  readonly item: UnifiedCapabilityItem;
  readonly aliases: ReadonlyArray<string>;
}> = [
  {
    item: {
      id: "capability_browser",
      kind: "capability",
      category: "Capabilities",
      capability: "browser",
      label: "Browser",
      description: "Use GOAT's built-in browser for this turn",
    },
    aliases: ["browser", "web", "preview"],
  },
  {
    item: {
      id: "capability_computer-use",
      kind: "capability",
      category: "Capabilities",
      capability: "computer-use",
      label: "Computer",
      description: "Use computer use to see and operate apps for this turn",
    },
    aliases: ["computer", "computer-use", "desktop", "cua", "screen"],
  },
  {
    item: {
      id: "capability_phone",
      kind: "capability",
      category: "Capabilities",
      capability: "phone",
      label: "Phone",
      description: "See and operate a connected phone or simulator for this turn",
    },
    aliases: ["phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile"],
  },
];

export interface BuildUnifiedAtMentionItemsInput {
  /** The language of the item descriptions (the page locale when absent). */
  readonly locale?: WebLocale | undefined;
  readonly rawQuery: string;
  readonly cwd: string | null;
  readonly threadId: string | null;
  readonly pathEntries: ReadonlyArray<{ readonly path: string; readonly kind: "file" | "directory" }>;
  readonly pathSearchTarget?: ComposerPathSearchTarget | null | undefined;
  readonly browserTabs: Readonly<Record<string, Goat2BrowserTab>> | null | undefined;
  readonly cards: Readonly<Record<string, ThreadCard>> | null | undefined;
  /** The bots a message here can reach (host/botIdentity.ts reachableBots). */
  readonly bots?: ReadonlyArray<BotProfile> | undefined;
  readonly searchedThreads?: ReadonlyArray<PaletteThreadSearchMatch> | undefined;
  readonly providers: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly catalogSkills: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  readonly globalSkills: ReadonlyArray<GlobalSkillEntry>;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
  readonly providerDriver?: string | null | undefined;
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  readonly computerUseTargets: ComputerUseTargets | null | undefined;
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
  readonly now?: number | undefined;
}

function catalogSourceToProviderKind(source: SkillSourceKind): ComposerSkillTriggerItem["sourceKind"] {
  switch (source) {
    case "workspace":
      return "repo";
    case "goat":
      return "goat";
    case "builtIn":
      return "builtin";
    case "antigravity":
    case "codex":
    case "claude":
    case "agents":
      return "personal";
  }
}

function isCuAppPayload(value: unknown): value is CuApp {
  return (
    value !== null &&
    typeof value === "object" &&
    "bundleId" in value &&
    typeof (value as { bundleId?: unknown }).bundleId === "string"
  );
}

function appItemFromCuApp(app: CuApp, category: "Apps" | "Recent", locale: WebLocale | undefined): UnifiedAppItem {
  const displayName = app.localizedName?.trim() || app.name;
  const secondaryParts: string[] = [];
  if (app.localizedName?.trim() && app.localizedName.trim() !== app.name) {
    secondaryParts.push(app.name);
  }
  secondaryParts.push(webT(app.running ? "settings.machines.card.running" : "providers.badge.installed", undefined, locale));
  return {
    id: `app:${app.bundleId}`,
    kind: "app",
    category,
    bundleId: app.bundleId,
    name: displayName,
    ...(app.bundlePath ? { bundlePath: app.bundlePath } : {}),
    ...(app.iconUrl ? { iconUrl: app.iconUrl } : {}),
    ...(app.localizedName ? { localizedName: app.localizedName } : {}),
    running: app.running,
    ...(app.frontmostBeforeGoat ? { frontmostBeforeGoat: true } : {}),
    ...(app.alwaysAllowed ? { alwaysAllowed: true } : {}),
    label: displayName,
    description: secondaryParts.join(" · "),
  };
}

function windowItemFromPayload(
  payload: WindowCandidatePayload,
  nested: boolean,
): UnifiedWindowItem {
  const appName = payload.app.localizedName?.trim() || payload.app.name;
  return {
    id: `window:${payload.app.bundleId}:${payload.window.windowId}`,
    kind: "window",
    category: nested ? "Apps" : "Windows",
    bundleId: payload.app.bundleId,
    appName,
    ...(payload.app.bundlePath ? { bundlePath: payload.app.bundlePath } : {}),
    ...(payload.app.iconUrl ? { iconUrl: payload.app.iconUrl } : {}),
    windowId: payload.window.windowId,
    windowTitle: payload.window.title,
    nested,
    running: payload.app.running,
    label: payload.window.title,
    description: appName,
  };
}

/**
 * Builds the unified `@` suggestion list using GOAT 2's ranking formula & section grouping.
 */
export function buildUnifiedAtMentionItems(
  input: BuildUnifiedAtMentionItemsInput,
): ReadonlyArray<UnifiedMentionItem> {
  const parsed = parseMentionQuery(input.rawQuery);
  const candidates: RankingCandidate<CandidatePayload>[] = [];

  // 0. Turn capabilities (@Browser / @Computer) — always available in unified `@` mentions
  for (const { item, aliases } of UNIFIED_CAPABILITY_CANDIDATES) {
    candidates.push({
      id: item.id,
      kind: "capability",
      primary: item.label,
      aliases,
      secondary: [
        {
          text: item.description,
          weight: SECONDARY_WEIGHT_DESCRIPTION,
          kind: "description",
        },
      ],
      label: item.label,
      data: { itemType: "capability", item },
    });
  }

  // 1. Skills (from full catalog merged with providerSkills when available, else legacy fallback)
  const trimmedMentionQuery = parsed.query.trim();
  const includeSkillPath = trimmedMentionQuery.startsWith("/");
  if (input.catalogSkills && input.catalogSkills.length > 0) {
    const mergedSkills = mergeCatalogAndProviderSkills({
      catalogSkills: input.catalogSkills,
      providerSkills: input.providerSkills,
      disabledGlobalSkills: input.disabledGlobalSkills,
      disabledBuiltInSkills: input.disabledBuiltInSkills,
      providerDriver: input.providerDriver,
    });
    const skillEntries: ReadonlyArray<{
      readonly skill: ComposerSkillEntry;
      readonly zone: "available" | "other";
    }> =
      trimmedMentionQuery.length > 0
        ? (() => {
            const twoZone = rankSkillsTwoZone({
              skills: mergedSkills,
              query: trimmedMentionQuery,
              providerDriver: input.providerDriver,
              getUsage: input.getUsage,
              getItemId: skillItemIdForCatalogEntry,
              now: input.now,
            });
            return [
              ...twoZone.available.map((e) => ({ skill: e.skill, zone: "available" as const })),
              ...twoZone.other.map((e) => ({ skill: e.skill, zone: "other" as const })),
            ];
          })()
        : (() => {
            const prepared = prepareSkillsForActiveHarness(mergedSkills, input.providerDriver);
            return [
              ...prepared.zone1.map((skill) => ({ skill, zone: "available" as const })),
              ...prepared.zone2.map((skill) => ({ skill, zone: "other" as const })),
            ];
          })();

    for (const { skill, zone } of skillEntries) {
      const id = skillItemIdForCatalogEntry(skill);
      const displayName = skill.displayName?.trim() || skill.name;
      const baseCand = skillEntryToCandidate(skill, id, {
        includePath: includeSkillPath,
        activeHarnessSkill: zone === "available",
      });
      const shadowed = Array.from(
        new Set([...(skill.shadowed ?? []), ...(skill.alsoIn ?? [])].filter((s) => s !== skill.source)),
      );
      const skillItem: UnifiedAtSkillItem = {
        id,
        kind: "skill",
        pickBehavior: skill.pickBehavior ?? "skill-chip",
        category: "Skills",
        name: skill.name,
        displayName,
        sourceKind: catalogSourceToProviderKind(skill.source),
        catalogSource: skill.source,
        zone,
        ...(skill.pluginName ? { pluginName: skill.pluginName } : {}),
        ...(shadowed.length > 0 ? { shadowed } : {}),
        label: displayName,
        description: skill.description?.trim() ?? "",
      };
      candidates.push({
        ...baseCand,
        data: { itemType: "skill", item: skillItem },
      });
    }
  } else {
    const fallbackSkills = buildSkillTriggerItems({
      globalSkills: input.globalSkills,
      disabledGlobalSkills: input.disabledGlobalSkills,
      disabledBuiltInSkills: input.disabledBuiltInSkills,
      providerDriver: input.providerDriver,
      providerSkills: input.providerSkills,
      deliveredBuiltInSkills: input.deliveredBuiltInSkills,
      query: "",
    });
    for (const skill of fallbackSkills) {
      const aliases = skill.name !== skill.displayName ? [skill.name] : [];
      if (skill.name.startsWith("goat:")) {
        aliases.push(skill.name.slice("goat:".length));
      }
      candidates.push({
        id: skill.id,
        kind: "skill",
        primary: skill.displayName,
        aliases,
        secondary: skill.description
          ? [{ text: skill.description, weight: SECONDARY_WEIGHT_DESCRIPTION, kind: "description" }]
          : undefined,
        label: skill.displayName,
        data: { itemType: "skill", item: { ...skill, category: "Skills" } },
      });
    }
  }

  // 2. Workspace files & folders
  for (const entry of input.pathEntries) {
    const label = basenameForChipPath(entry.path);
    const pathItem: UnifiedPathItem = {
      id: `path:${entry.path}`,
      kind: "path",
      category: "Files & folders",
      path: entry.path,
      pathKind: entry.kind,
      ...(input.pathSearchTarget !== undefined ? { searchTarget: input.pathSearchTarget } : {}),
      label,
      description: entry.path,
    };
    candidates.push({
      id: pathItem.id,
      kind: "file",
      primary: label,
      secondary: [{ text: entry.path, weight: SECONDARY_WEIGHT_PATH_OR_URL, kind: "path" }],
      label,
      data: { itemType: "path", item: pathItem },
    });
  }

  // 3. Open browser tabs (attached to current thread -> +4 state bonus)
  if (input.browserTabs) {
    for (const tab of Object.values(input.browserTabs)) {
      const url = tab.url?.trim();
      if (!url) continue;
      const title = tab.title?.trim() || url;
      const tabItem: UnifiedTabItem = {
        id: `tab:${tab.tabId}`,
        kind: "tab",
        category: "Open tabs",
        tabId: tab.tabId,
        title,
        url,
        label: title,
        description: url,
      };
      candidates.push({
        id: tabItem.id,
        kind: "tab",
        primary: title,
        secondary: [{ text: url, weight: SECONDARY_WEIGHT_PATH_OR_URL, kind: "path" }],
        label: title,
        state: { tabAttachedToThread: true },
        data: { itemType: "tab", item: tabItem },
      });
    }
  }

  for (const bot of input.bots ?? []) {
    const name = bot.name.trim() || bot.botId;
    const purpose = bot.purpose.trim();
    candidates.push({
      id: `bot:${bot.botId}`,
      kind: "bot",
      primary: name,
      // "@GOAT에게" still finds GOAT.
      aliases: botMentionAliases(parsed.query, name, bot.botId),
      ...(purpose ? { secondary: [{ text: purpose, weight: SECONDARY_WEIGHT_DESCRIPTION }] } : {}),
      label: name,
      data: {
        itemType: "bot",
        item: {
          id: `bot:${bot.botId}`,
          kind: "bot",
          category: "Bots",
          botId: bot.botId,
          threadId: bot.sessionThreadId,
          main: bot.role === "main",
          face: bot.face,
          label: name,
          description: purpose,
        },
      },
    });
  }

  const threadKey = (host: string | undefined, id: string) => host ? `${host}:${id}` : `local:${id}`;
  const activeParts = input.threadId ? threadKeyParts(input.threadId) : null;
  const activeRawThreadId = activeParts?.threadId ?? input.threadId;
  const activeHost =
    activeParts?.nodeId ?? (input.threadId ? input.cards?.[input.threadId]?.machine?.nodeId : undefined);
  const machineNameByHost = new Map<string, string>();
  for (const card of Object.values(input.cards ?? {})) {
    if (card.machine?.name.trim()) machineNameByHost.set(card.machine.nodeId, card.machine.name.trim());
  }
  // 4. Threads (excluding active thread, bots, archived, side chats)
  if (input.cards) {
    const activeProjectId =
      input.threadId && input.cards[input.threadId]
        ? input.cards[input.threadId]?.projectId ?? null
        : null;
    for (const card of Object.values(input.cards)) {
      if (card.id === activeRawThreadId && card.machine?.nodeId === activeHost) continue;
      if (card.kind === "bot" || card.kind === "worker" || card.parent != null) continue;
      if (card.archivedAt) continue;
      if (card.sideChatOf) continue;
      const title = card.title?.trim() || card.id;
      const cardCwd = effectiveThreadCwd(card);
      const cwdBase = cardProjectLabel(card);
      const threadItem: UnifiedThreadItem = {
        id: card.machine ? `thread:${card.machine.nodeId}:${card.id}` : `thread:${card.id}`,
        kind: "thread",
        category: "Threads",
        threadId: card.id,
        ...(card.machine ? { host: card.machine.nodeId, machine: card.machine } : {}),
        title,
        label: title,
        description: card.machine ? webT("composer.threadMachine", { machine: card.machine.name.trim() || card.machine.nodeId }, input.locale) : cwdBase || webT("composer.thread", undefined, input.locale),
      };
      const updatedMs = card.updatedAt ? Date.parse(card.updatedAt) : NaN;
      const inCurrentProject = Boolean(
        (activeProjectId && card.projectId === activeProjectId) ||
          (input.cwd && (cardCwd === input.cwd || card.workspace?.root === input.cwd)),
      );
      candidates.push({
        id: threadItem.id,
        kind: "thread",
        primary: title,
        aliases: cwdBase ? [cwdBase] : undefined,
        secondary: [{ text: card.id, weight: SECONDARY_WEIGHT_PATH_OR_URL }],
        label: title,
        state: { threadInCurrentProject: inCurrentProject },
        usage: Number.isFinite(updatedMs) ? { lastUsedAt: updatedMs } : undefined,
        data: { itemType: "thread", item: threadItem },
      });
    }
  }

  // Cards remain authoritative for duplicates and their existing ranking and exclusions.
  const seenThreads = new Set(Object.values(input.cards ?? {}).map((card) => threadKey(card.machine?.nodeId, card.id)));
  for (const match of input.searchedThreads ?? []) {
    const key = threadKey(match.host, match.threadId);
    if (seenThreads.has(key) || (match.threadId === activeRawThreadId && match.host === activeHost) || match.archived || match.kind === "bot" || match.kind === "worker" || match.sideChat === true || match.source !== "title") continue;
    seenThreads.add(key);
    const title = match.title.trim() || match.threadId;
    const hostLabel = match.host ? match.hostName?.trim() || machineNameByHost.get(match.host) || match.host : undefined;
    const threadItem: UnifiedThreadItem = {
      id: match.host ? `thread:${match.host}:${match.threadId}` : `thread:${match.threadId}`, kind: "thread", category: "Threads",
      threadId: match.threadId,
      ...(match.host ? { host: match.host, machine: { nodeId: match.host, name: hostLabel || match.host } } : {}),
      title, label: title,
      description: hostLabel ? webT("composer.threadMachine", { machine: hostLabel }, input.locale) : webT("composer.thread", undefined, input.locale),
    };
    const updatedMs = Date.parse(match.updatedAt);
    const activeProjectId = input.threadId ? input.cards?.[input.threadId]?.projectId : null;
    candidates.push({
      id: threadItem.id, kind: "thread", primary: title,
      secondary: [{ text: match.threadId, weight: SECONDARY_WEIGHT_PATH_OR_URL }],
      label: title,
      state: { threadInCurrentProject: Boolean(activeProjectId && match.projectId === activeProjectId) },
      usage: Number.isFinite(updatedMs) ? { lastUsedAt: updatedMs } : undefined,
      data: { itemType: "thread", item: threadItem },
    });
  }

  // 5. Models (enabled, non-disabled probe, non-legacy, >= 2 query chars)
  const effectiveQuery = parsed.query.trim();
  if (input.providers && parsed.prefix === null && effectiveQuery.length >= 2) {
    for (const entry of input.providers) {
      if (!entry.enabled || entry.probe.status === "disabled") continue;
      const providerLabel = entry.displayName?.trim() || entry.instanceId;
      for (const model of entry.probe.models as ReadonlyArray<ServerProviderModel>) {
        if (model.isLegacy) continue;
        const shortName = resolveModelShortName(model, entry.driver) ?? model.name;
        const modelItem: UnifiedModelItem = {
          id: `model:${entry.instanceId}/${model.slug}`,
          kind: "model",
          category: "Models",
          instanceId: entry.instanceId,
          model: model.slug,
          driver: entry.driver,
          label: shortName,
          description: `${providerLabel} · ${model.slug}`,
        };
        const aliases = [model.name, model.slug].filter((v) => v !== shortName);
        candidates.push({
          id: modelItem.id,
          kind: "model",
          primary: shortName,
          aliases,
          secondary: [
            { text: providerLabel, weight: SECONDARY_WEIGHT_DESCRIPTION },
            ...(model.subProvider
              ? [{ text: model.subProvider, weight: SECONDARY_WEIGHT_DESCRIPTION }]
              : []),
          ],
          label: shortName,
          data: { itemType: "model", item: modelItem },
        });
      }
    }
  }

  const sectionResult = buildMentionSections<CandidatePayload>({
    rawQuery: input.rawQuery,
    candidates,
    apps: input.computerUseTargets?.apps ?? [],
    computerUseStatus: input.computerUseTargets?.status,
    computerUseReason: input.computerUseTargets?.reason,
    computerUseSettingsAction: input.computerUseTargets?.settingsAction,
    now: input.now,
    getUsage: input.getUsage,
  });

  const out: UnifiedMentionItem[] = [];
  for (const section of sectionResult.sections) {
    const isRecent = section.kind === "recent";
    for (const entry of section.items) {
      if (entry.entryType === "category") {
        out.push({
          id: entry.category.id,
          kind: "category",
          category: "Categories",
          prefix: entry.category.prefix,
          label: entry.category.label,
          description: entry.category.description,
        });
        continue;
      }
      if (entry.entryType === "cua-notice") {
        out.push({
          id: entry.notice.id,
          kind: "cua-notice",
          category: "Apps",
          reason: entry.notice.reason,
          ...(entry.notice.settingsAction
            ? { settingsAction: entry.notice.settingsAction }
            : {}),
          label: "Computer use unavailable",
          description: entry.notice.reason,
        });
        continue;
      }
      if (entry.entryType === "window") {
        const payload = entry.ranked.candidate.data;
        if (payload) {
          out.push(windowItemFromPayload(payload, section.kind !== "window"));
        }
        continue;
      }
      const payload = entry.ranked.candidate.data;
      if (!payload) continue;
      if (isCuAppPayload(payload)) {
        out.push(appItemFromCuApp(payload, isRecent ? "Recent" : "Apps", input.locale));
        continue;
      }
      switch (payload.itemType) {
        case "bot":
          out.push({ ...payload.item, category: isRecent ? "Recent" : "Bots" });
          break;
        case "capability":
          out.push({
            ...payload.item,
            category: isRecent ? "Recent" : "Capabilities",
          });
          break;
        case "path":
          out.push({
            ...payload.item,
            category: isRecent ? "Recent" : MENTION_SECTION_LABEL.file as "Files & folders",
          });
          break;
        case "tab":
          out.push({
            ...payload.item,
            category: isRecent ? "Recent" : "Open tabs",
          });
          break;
        case "thread":
          out.push({
            ...payload.item,
            category: isRecent ? "Recent" : "Threads",
          });
          break;
        case "model":
          out.push({
            ...payload.item,
            category: isRecent ? "Recent" : "Models",
          });
          break;
        case "skill":
          out.push({
            ...payload.item,
            category: isRecent ? "Recent" : "Skills",
          });
          break;
      }
    }
  }

  return out;
}
