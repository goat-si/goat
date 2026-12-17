import * as Hash from "effect/Hash";
import { threadPullRequestKeyOf } from "@goat2/client-runtime/thread-pull-requests";
import { useSafeGT } from "../../i18n/safeGT";
import * as Dialog from "../../components/ui/Dialog";
import type {
  EnvironmentId,
  ProjectId,
  ProviderInteractionMode,
  RepositoryIdentity,
  ServerProvider,
  ServerProviderSkill,
  ServerSettings,
} from "@goat2/contracts";
import { composerThreadSearchEnvironments } from "@goat2/client-runtime/composerThreadItems";
import {
  composerThreadMayRunUnattended,
  matchComposerAppItems,
  matchComposerCapabilityItems,
  turnCapabilityAvailability,
} from "@goat2/client-runtime/composerCapabilityItems";
import {
  appCapabilityContextRecord,
  turnCapabilityContextRecord,
} from "@goat2/shared/turnCapabilities";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";

const EMPTY_THREAD_SHELLS: ReadonlyArray<EnvironmentThreadShell> = [];
import { COMPOSER_CONTEXT_MAX_RECORDS, ComposerContextId } from "@goat2/contracts";
import { formatComposerContextReference } from "@goat2/shared/composerContextReferences";
import { pullRequestComposerContext, threadComposerContext } from "../../lib/composerContext";
import { PLAN_MODE_ENABLED, providerOffersPlan } from "../../state/legacy-plan-mode";
import { useThreadContextHosts } from "../../lib/useThreadContextHosts";
import { uuidv4 } from "../../lib/uuid";
import {
  getComposerDraftSnapshot,
  useComposerDraftSelection,
  setComposerDraftContext,
} from "../../state/use-composer-drafts";
import { USAGE_LIMITS_COMMAND } from "@goat2/shared/usageLimits";
import {
  serializeComposerFileLink,
  type ComposerTrigger,
} from "@goat2/client/composer-trigger";
import {
  dedupeProviderSkillsByName,
  getProviderSkillsForSlashMenu,
  getProviderSlashCommandsForSlashMenu,
  isProviderSkillUserInvocable,
} from "@goat2/client/provider-skills";
import {
  resolveProviderSkillsForCwd,
  resolveProviderSlashCommandsForCwd,
  withBuiltInProviderSkills,
} from "@goat2/client-runtime/providerSkills";
import { useAtomRefresh } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { useEffect, useState } from "react";
import { useNavigation } from "@react-navigation/native";

import type { ComposerEditorSelection } from "../../components/ComposerEditor";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { providerWorkspaceSnapshotRefresh } from "../../state/provider-workspace-snapshot-refresh";
import {
  useComposerPathSearch,
  useComposerPullRequestSearch,
  useThreadSearch,
} from "../../state/queries";
import type { ComposerCommandItem } from "./ComposerCommandPopover";
import {
  detectMobileComposerTrigger,
  isSameMobileTrigger,
  MIN_MODEL_MENTION_QUERY_LENGTH,
  MOBILE_BARE_AT_CATEGORIES,
  parseMobileMentionQuery,
  rankMobileUnifiedMentions,
  replaceTriggerRangeCleanly,
  scoreMobileCandidateText,
  scoreMobileSlashCommand,
  shouldFetchMobileComputerUseTargets,
  type MobileMentionCandidate,
} from "./composerTriggerParity";
import { useComposerCapabilityContext } from "./useComposerCapabilityContext";
import { buildComposerModelItems } from "./composerModelMentions";
import { formatComposerModelMention } from "@goat2/client/composer-model-mentions";
import type { ModelOption } from "../../lib/modelOptions";
import {
  buildMobileSkillSearchFields,
  buildMobileSkillTriggerItems,
} from "./mobileCrossHarnessSkills";
import {
  computeMobileFrecency,
  computeMobileLatchBonus,
  getMobileMentionUsage,
  recordMobileMentionPick,
  useMobileMentionUsageVersion,
} from "./mobileMentionUsageStore";

const idleWorkspaceSnapshotRefreshAtom: Atom.Atom<unknown> = Atom.make<void>(undefined).pipe(
  Atom.withLabel("mobile:provider-workspace-snapshot-refresh:idle"),
);

const CAPABILITY_ALIASES: Readonly<Record<string, ReadonlyArray<string>>> = {
  browser: ["browser", "web", "preview"],
  "computer-use": ["computer", "computer-use", "computer use", "desktop", "cua", "screen", "apps"],
  phone: ["phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile"],
};

const MOBILE_PHONE_CAPABILITY_ITEM: ComposerCommandItem = {
  id: "capability:phone",
  type: "phone-capability",
  label: "Phone",
  description: "See and operate a connected device or simulator for this turn",
};

function composerSelectionAtEnd(draftMessage: string): ComposerEditorSelection {
  return { start: draftMessage.length, end: draftMessage.length };
}

export function resolveComposerMenuSelection(input: {
  readonly draftMessage: string;
  readonly ownerKey: string | null;
  readonly inserted: ComposerEditorSelection | null;
  readonly local: {
    readonly ownerKey: string | null;
    readonly start: number;
    readonly end: number;
  };
}): ComposerEditorSelection {
  if (input.inserted) return input.inserted;
  if (input.local.ownerKey !== input.ownerKey) return composerSelectionAtEnd(input.draftMessage);
  const length = input.draftMessage.length;
  return { start: Math.min(input.local.start, length), end: Math.min(input.local.end, length) };
}

export function buildComposerSlashCommandItems(input: {
  readonly query: string;
  readonly atMessageStart: boolean;
  readonly hasThread: boolean;
  readonly hasCompactableConversation?: boolean;
  readonly offersUsageLimits?: boolean;
  readonly offersSideChat?: boolean;
  readonly offersFork?: boolean;
  /** Send runs /fork as GOAT's command here, so a provider's /fork would never reach it. */
  readonly reservesFork?: boolean;
  readonly offersClear?: boolean;
  /** The thread's Board is available: GOAT's /board opens it, in place of a provider's /board. */
  readonly offersBoard?: boolean;
  readonly allowInteractionMode: boolean;
  readonly selectedProviderStatus: Pick<
    ServerProvider,
    "driver" | "slashCommands" | "showInteractionModeToggle"
  > | null;
}): ComposerCommandItem[] {
  const query = input.query.replace(/^\/+/, "").toLowerCase();
  const allowInteractionMode =
    input.allowInteractionMode && providerOffersPlan(input.selectedProviderStatus);
  const builtInCandidates: Array<{
    readonly item: ComposerCommandItem;
    readonly name: string;
    readonly description: string;
  }> = [];

  builtInCandidates.push(
    {
      name: "model",
      description: "Switch model",
      item: {
        id: "cmd:model",
        type: "slash-command",
        command: "model",
        label: "/model",
        description: "Switch model",
      },
    },
    {
      name: "status",
      description: "Show session status",
      item: {
        id: "cmd:status",
        type: "slash-command",
        command: "status",
        label: "/status",
        description: "Show session status",
      },
    },
  );
  if (input.offersBoard) {
    builtInCandidates.push({
      name: "board",
      description: "Open the board",
      item: {
        id: "cmd:board",
        type: "slash-command",
        command: "board",
        label: "/board",
        description: "Open the board",
      },
    });
  }
  if (allowInteractionMode) {
    builtInCandidates.push(
      {
        name: "plan",
        description: "Switch to plan mode",
        item: {
          id: "cmd:plan",
          type: "slash-command",
          command: "plan",
          label: "/plan",
          description: "Switch to plan mode",
        },
      },
      {
        name: "default",
        description: "Switch to default mode",
        item: {
          id: "cmd:default",
          type: "slash-command",
          command: "default",
          label: "/default",
          description: "Switch to default mode",
        },
      },
    );
  }

  // Providers expand commands only at the start of a message. GOAT commands
  // change local state and do not have this restriction.
  if (input.atMessageStart) {
    if (input.offersSideChat) {
      for (const command of ["side", "btw"] as const) {
        const description = command === "side" ? "Ask a side question" : "Same as /side";
        builtInCandidates.push({
          name: command,
          description,
          item: {
            id: `cmd:${command}`,
            type: "slash-command",
            command,
            label: `/${command}`,
            description,
          },
        });
      }
    }
    if (input.offersFork) {
      builtInCandidates.push({
        name: "fork",
        description: "Fork this thread",
        item: {
          id: "cmd:fork",
          type: "slash-command",
          command: "fork",
          label: "/fork",
          description: "Fork this thread",
        },
      });
    }
    if (input.offersClear) {
      builtInCandidates.push({
        name: "clear",
        description: "Clear context and start a fresh session",
        item: {
          id: "cmd:clear",
          type: "slash-command",
          command: "clear",
          label: "/clear",
          description: "Clear context and start a fresh session",
        },
      });
    }
    for (const command of input.selectedProviderStatus?.slashCommands ?? []) {
      if (command.name === "compact" && !input.hasCompactableConversation) continue;
      if (command.name === "fork" && input.reservesFork) continue;
      if (command.name === "clear" && input.offersClear) continue;
      if (command.name === "board" && input.offersBoard) continue;
      if (command.name === USAGE_LIMITS_COMMAND.name && input.offersUsageLimits && !input.hasThread) {
        continue;
      }
      if (
        !input.hasThread &&
        input.selectedProviderStatus?.driver === "codex" &&
        command.name === "feedback"
      ) {
        continue;
      }
      const description = command.description ?? "";
      builtInCandidates.push({
        name: command.name,
        description,
        item: {
          id: `pcmd:${command.name}`,
          type: "provider-slash-command",
          command,
          label: `/${command.name}`,
          description,
        },
      });
    }
  }

  if (!query) {
    return builtInCandidates.map((entry) => entry.item);
  }

  return builtInCandidates
    .flatMap((entry, index) => {
      const score = scoreMobileSlashCommand(entry.name, entry.description, query);
      return score === null ? [] : [{ item: entry.item, score, index }];
    })
    .sort((left, right) => right.score - left.score || left.index - right.index)
    .map((entry) => entry.item);
}

export function resolveComposerCommandSelection(input: {
  readonly draftMessage: string;
  readonly trigger: Pick<ComposerTrigger, "rangeStart" | "rangeEnd">;
  readonly item: ComposerCommandItem;
  readonly allowInteractionMode: boolean;
}): {
  readonly text: string;
  readonly cursor: number;
  readonly interactionMode: ProviderInteractionMode | null;
  /** The composer should start a fork; the token is already gone. */
  readonly fork?: true;
  /** The composer should clear the session context; the token is already gone. */
  readonly clear?: true;
} {
  const { draftMessage, trigger, item } = input;
  if (item.type === "category") {
    return {
      ...replaceTriggerRangeCleanly(draftMessage, trigger.rangeStart, trigger.rangeEnd, item.prefix, {
        appendSpace: false,
        swallowTrailingSpace: false,
      }),
      interactionMode: null,
    };
  }
  if (item.type === "slash-command" && item.command === "clear") {
    return {
      ...replaceTriggerRangeCleanly(draftMessage, trigger.rangeStart, trigger.rangeEnd, "", {
        appendSpace: false,
        swallowTrailingSpace: true,
      }),
      interactionMode: null,
      clear: true,
    };
  }
  if (item.type === "slash-command" && item.command === "fork") {
    return {
      ...replaceTriggerRangeCleanly(draftMessage, trigger.rangeStart, trigger.rangeEnd, "", {
        appendSpace: false,
        swallowTrailingSpace: true,
      }),
      interactionMode: null,
      fork: true,
    };
  }
  if (
    PLAN_MODE_ENABLED &&
    input.allowInteractionMode &&
    item.type === "slash-command" &&
    (item.command === "plan" || item.command === "default")
  ) {
    return {
      ...replaceTriggerRangeCleanly(draftMessage, trigger.rangeStart, trigger.rangeEnd, "", {
        appendSpace: false,
        swallowTrailingSpace: true,
      }),
      interactionMode: item.command,
    };
  }

  let insertion = "";
  if (item.type === "path") {
    insertion = serializeComposerFileLink(item.path);
  } else if (item.type === "skill") {
    insertion = `$${item.skill.name}`;
  } else if (item.type === "slash-command") {
    insertion = `/${item.command}`;
  } else if (item.type === "provider-slash-command") {
    insertion = `/${item.command.name}`;
  } else if (item.type === "model") {
    insertion = formatComposerModelMention(
      item.option.selection.instanceId,
      item.option.selection.model,
    );
  }
  return {
    ...replaceTriggerRangeCleanly(draftMessage, trigger.rangeStart, trigger.rangeEnd, insertion, {
      appendSpace: true,
    }),
    interactionMode: null,
  };
}

export { resolveComposerSendIntercept } from "./composerSendIntercept";

export function useComposerCommandMenu({
  draftMessage,
  ownerKey,
  environmentId,
  threadShells = EMPTY_THREAD_SHELLS,
  thread = null,
  projectCwd,
  pullRequestProjectId = null,
  pullRequestRepositoryIdentity = null,
  selectedProviderStatus,
  serverConfig = null,
  hasThread,
  hasCompactableConversation,
  offersUsageLimits = false,
  offersSideChat = false,
  offersFork = false,
  reservesFork = false,
  offersClear = false,
  enabled = true,
  onChangeDraftMessage,
  onUpdateInteractionMode,
  onUsageLimits,
  onShowStatus,
  onOpenModelPicker,
  modelOptions = [],
  modelProviders = [],
  onFork,
  onClear,
  onOpenBoard,
}: {
  readonly draftMessage: string;
  readonly ownerKey: string | null;
  readonly environmentId: EnvironmentId | null;
  readonly threadShells?: ReadonlyArray<EnvironmentThreadShell>;
  /** The composer's thread, with the draft's unsent settings such as plan mode applied. */
  readonly thread?:
    | (Pick<EnvironmentThreadShell, "id" | "projectId" | "pullRequests" | "interactionMode"> &
        Partial<Pick<EnvironmentThreadShell, "sideChatOf" | "lineage" | "source">>)
    | null;
  readonly projectCwd: string | null;
  readonly pullRequestProjectId?: ProjectId | null;
  readonly pullRequestRepositoryIdentity?: RepositoryIdentity | null;
  readonly selectedProviderStatus: ServerProvider | null;
  /** Decides which of GOAT's built-in skills the menu lists for this provider and project. */
  readonly serverConfig?: {
    readonly providers?: ReadonlyArray<ServerProvider>;
    readonly settings: Pick<
      ServerSettings,
      "enableCua" | "disabledBuiltInSkills" | "projectSettingsOverrides"
    >;
    readonly environment: {
      readonly capabilities: {
        readonly builtInSkills?: ReadonlyArray<string>;
        readonly devDisciplineSkill?: boolean;
      };
    };
  } | null;
  readonly hasThread: boolean;
  readonly hasCompactableConversation: boolean;
  readonly offersUsageLimits?: boolean;
  readonly offersSideChat?: boolean;
  /** The thread can be forked; the caller decides availability. */
  readonly offersFork?: boolean;
  readonly reservesFork?: boolean;
  readonly offersClear?: boolean;
  readonly enabled?: boolean;
  readonly onChangeDraftMessage: (value: string) => void;
  readonly onUpdateInteractionMode?: (mode: ProviderInteractionMode) => void;
  readonly onUsageLimits?: () => void;
  readonly onShowStatus?: () => void;
  readonly onOpenModelPicker: () => void;
  readonly modelOptions?: ReadonlyArray<ModelOption>;
  readonly modelProviders?: ReadonlyArray<ServerProvider>;
  readonly onFork?: () => void;
  readonly onClear?: () => void;
  /** Set while the thread's Board is available; /board opens it. */
  readonly onOpenBoard?: () => void;
}) {
  const navigation = useNavigation();
  const gt = useSafeGT();
  // Subscribe to persistent mention/skill usage picks so ranking updates immediately after selection.
  useMobileMentionUsageVersion();
  const [expandedOtherHarnesses, setExpandedOtherHarnesses] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const currentThreadId = thread?.id ?? null;
  const threadPullRequests = thread?.pullRequests;
  // The server lists a fork's own origin repository, not the upstream its identity names.
  const pullRequestRepository =
    pullRequestRepositoryIdentity?.origin?.displayName ??
    pullRequestRepositoryIdentity?.displayName ??
    null;
  const [localSelection, setLocalSelection] = useState(() => ({
    ownerKey,
    ...composerSelectionAtEnd(draftMessage),
  }));
  const [dismissedTrigger, setDismissedTrigger] = useState<{
    readonly ownerKey: string | null;
    readonly kind: ComposerTrigger["kind"];
    readonly rangeStart: number;
  } | null>(null);
  // Thread mentions rank by recency as of when the composer mounted.
  const [now] = useState(() => Date.now());
  const insertedSelection = useComposerDraftSelection(ownerKey, draftMessage);
  const selection = resolveComposerMenuSelection({
    draftMessage,
    ownerKey,
    inserted: insertedSelection,
    local: localSelection,
  });
  const setSelection = (next: ComposerEditorSelection) =>
    setLocalSelection({ ownerKey, start: next.start, end: next.end });

  const skills = withBuiltInProviderSkills(
    selectedProviderStatus ? resolveProviderSkillsForCwd(selectedProviderStatus, projectCwd) : [],
    selectedProviderStatus,
    serverConfig?.settings,
    {
      builtInSkills: serverConfig?.environment.capabilities.builtInSkills,
      devDisciplineSkill: serverConfig?.environment.capabilities.devDisciplineSkill,
      projectId: thread?.projectId,
    },
  );
  const selectedProviderInstanceId = selectedProviderStatus?.instanceId;
  const refreshWorkspaceSnapshot = useAtomRefresh(
    environmentId && projectCwd && selectedProviderInstanceId
      ? providerWorkspaceSnapshotRefresh({
          environmentId,
          instanceId: selectedProviderInstanceId,
          cwd: projectCwd,
        })
      : idleWorkspaceSnapshotRefreshAtom,
  );
  // Recheck stale snapshots only when the environment, workspace cwd, or provider instance changes — never per keystroke.
  useEffect(() => {
    refreshWorkspaceSnapshot();
  }, [refreshWorkspaceSnapshot]);
  const onSelectionChange = (nextSelection: ComposerEditorSelection) => {
    setSelection(nextSelection);
  };

  const rawTrigger = (() => {
    if (!enabled || selection.start !== selection.end) {
      return null;
    }
    return detectMobileComposerTrigger(draftMessage, selection.end);
  })();

  const isDismissed =
    dismissedTrigger !== null &&
    dismissedTrigger.ownerKey === ownerKey &&
    isSameMobileTrigger(dismissedTrigger, rawTrigger);
  const trigger = isDismissed ? null : rawTrigger;

  useEffect(() => {
    if (
      dismissedTrigger !== null &&
      (dismissedTrigger.ownerKey !== ownerKey ||
        !isSameMobileTrigger(dismissedTrigger, rawTrigger))
    ) {
      setDismissedTrigger(null);
    }
  }, [dismissedTrigger, ownerKey, rawTrigger]);

  const dismiss = () => {
    if (rawTrigger) {
      setDismissedTrigger({
        ownerKey,
        kind: rawTrigger.kind,
        rangeStart: rawTrigger.rangeStart,
      });
    }
  };

  const parsedMention = trigger?.kind === "path" ? parseMobileMentionQuery(trigger.query) : null;
  const isBareAt =
    parsedMention !== null &&
    parsedMention.prefix === null &&
    parsedMention.query.trim().length === 0;
  const shouldSearchFiles =
    parsedMention !== null &&
    !isBareAt &&
    (parsedMention.prefix === null || parsedMention.prefix === "file");
  const shouldSearchThreads =
    parsedMention !== null &&
    !isBareAt &&
    (parsedMention.prefix === null || parsedMention.prefix === "thread");
  const shouldFetchApps =
    trigger?.kind === "path" && shouldFetchMobileComputerUseTargets(trigger.query);

  const currentThreadSource =
    thread?.source ?? threadShells.find((shell) => shell.id === currentThreadId)?.source;
  const verifiedThreadHosts = useThreadContextHosts(environmentId);
  const capabilityContext = useComposerCapabilityContext({
    environmentId,
    active:
      trigger?.kind === "path" &&
      (parsedMention?.prefix === null ||
        parsedMention?.prefix === "capability" ||
        parsedMention?.prefix === "app"),
    turn: {
      interactionMode: PLAN_MODE_ENABLED ? (thread?.interactionMode ?? "default") : "default",
      providerDrivers: selectedProviderStatus === null ? [] : [selectedProviderStatus.driver],
      mayRunUnattended: composerThreadMayRunUnattended(currentThreadId, currentThreadSource),
    },
  });
  // Bare `@` never fetches CUA apps (matches desktop `shouldFetchComputerUseTargets`).
  const computerUseAppsQuery = useEnvironmentQuery(
    shouldFetchApps && environmentId !== null
      ? serverEnvironment.computerUseApps({ environmentId, input: {} })
      : null,
  );
  const computerUseApps = computerUseAppsQuery.error
    ? undefined
    : computerUseAppsQuery.data?.apps;
  const pathSearch = useComposerPathSearch({
    environmentId,
    cwd: shouldSearchFiles ? projectCwd : null,
    threadId: thread?.id ?? null,
    query: shouldSearchFiles ? (parsedMention?.query ?? null) : null,
  });
  // Older settled threads may be missing from the shells on any reachable host.
  const threadSearch = useThreadSearch(
    composerThreadSearchEnvironments(shouldSearchThreads ? environmentId : null, verifiedThreadHosts),
    shouldSearchThreads ? (parsedMention?.query ?? "") : "",
    { titlesOnly: true },
  );
  const pullRequestSearch = useComposerPullRequestSearch({
    environmentId,
    projectId: pullRequestProjectId,
    threadId: thread?.id ?? null,
    repository: pullRequestRepository,
    selectedRepository: pullRequestRepositoryIdentity?.displayName ?? null,
    threadPullRequests,
    query: trigger?.kind === "pull-request" ? trigger.query : null,
  });

  const items = ((): ComposerCommandItem[] => {
    if (!trigger) return [];

    if (trigger.kind === "pull-request") {
      return pullRequestSearch.entries.map((entry) => ({
        id: `pr:${entry.projectId}:${threadPullRequestKeyOf(entry)}`,
        type: "pull-request",
        section: "Pull requests",
        pullRequest: {
          number: entry.number,
          title: entry.title,
          url: entry.url,
          headBranch: entry.headBranch,
          baseBranch: entry.baseBranch,
          state: entry.state,
          isDraft: entry.isDraft,
        },
        label: `#${entry.number}`,
        description: `${entry.isDraft ? "Draft" : entry.state} · ${
          entry.repository.toLowerCase() === pullRequestSearch.repository?.toLowerCase()
            ? ""
            : `${entry.repository} · `
        }${entry.title}`,
      }));
    }

    if (trigger.kind === "slash-command") {
      const q = trigger.query.replace(/^\/+/, "").toLowerCase();
      const visibleSkills = getProviderSkillsForSlashMenu(skills, true);
      const commandItems = buildComposerSlashCommandItems({
        query: q,
        atMessageStart: trigger.rangeStart === 0,
        hasThread,
        hasCompactableConversation,
        offersSideChat:
          offersSideChat &&
          hasThread &&
          thread?.sideChatOf == null &&
          thread?.lineage?.relationshipToParent !== "subagent",
        offersUsageLimits,
        offersFork: offersFork && hasThread && onFork !== undefined,
        reservesFork: reservesFork && hasThread,
        offersClear: offersClear && hasThread && onClear !== undefined,
        offersBoard: hasThread && onOpenBoard !== undefined,
        allowInteractionMode: onUpdateInteractionMode !== undefined,
        selectedProviderStatus: selectedProviderStatus
          ? {
              ...selectedProviderStatus,
              slashCommands: getProviderSlashCommandsForSlashMenu(
                resolveProviderSlashCommandsForCwd(selectedProviderStatus, projectCwd),
                visibleSkills,
              ),
            }
          : null,
      });

      const skillQuery =
        q === "skill" ? "" : q.startsWith("skill:") ? q.slice("skill:".length) : q;

      const toSlashSkillItem = (skill: ServerProviderSkill): ComposerCommandItem => ({
        id: `skill:${skill.name}`,
        type: "skill",
        section: "Skills",
        skill,
        label: `/skill:${skill.name}`,
        description: skill.shortDescription ?? skill.description ?? "",
      });

      const matchedSkills =
        skillQuery.length === 0
          ? visibleSkills.map(toSlashSkillItem)
          : visibleSkills
              .flatMap((skill) => {
                const textMatch = scoreMobileCandidateText(
                  skillQuery,
                  buildMobileSkillSearchFields(skill),
                );
                if (textMatch === null) return [];
                const usage = getMobileMentionUsage(`skill:${skill.name}`);
                const frecency = computeMobileFrecency("skill", usage, now);
                const latchBonus = computeMobileLatchBonus(skillQuery, textMatch, usage, now);
                const score = 100 * textMatch + Math.min(30, 6 + 20 * frecency) + latchBonus;
                return [{ skill, score }];
              })
              .sort(
                (left, right) =>
                  right.score - left.score || left.skill.name.localeCompare(right.skill.name),
              )
              .map(({ skill }) => toSlashSkillItem(skill));

      // Typing a prefix of "skill" (e.g. `/sk`) also surfaces all visible skills (desktop parity).
      if (
        q.length > 0 &&
        q !== "skill" &&
        !q.startsWith("skill:") &&
        "skill".startsWith(q)
      ) {
        const matchedIds = new Set(matchedSkills.map((item) => item.id));
        const extraSkills = visibleSkills
          .map(toSlashSkillItem)
          .filter((item) => !matchedIds.has(item.id));
        return [...commandItems, ...matchedSkills, ...extraSkills];
      }

      return [...commandItems, ...matchedSkills];
    }

    if (trigger.kind === "skill") {
      return buildMobileSkillTriggerItems({
        activeSkills: skills,
        selectedProviderStatus,
        allProviders: serverConfig?.providers ?? modelProviders,
        projectCwd,
        query: trigger.query,
        expandedOtherHarnesses,
        getUsage: getMobileMentionUsage,
        now,
      });
    }

    if (trigger.kind === "path" && parsedMention !== null) {
      if (isBareAt) {
        const capabilities: ComposerCommandItem[] = [
          ...matchComposerCapabilityItems("", capabilityContext).map((item) => ({
            ...item,
            section: "Capabilities",
          })),
          { ...MOBILE_PHONE_CAPABILITY_ITEM, section: "Capabilities" },
        ];
        return [...capabilities, ...MOBILE_BARE_AT_CATEGORIES];
      }

      const candidates: MobileMentionCandidate<ComposerCommandItem>[] = [];

      // 1. Capabilities (@Browser, @Computer, @Phone)
      for (const cap of matchComposerCapabilityItems("", capabilityContext)) {
        candidates.push({
          id: cap.id,
          kind: "capability",
          item: cap,
          fields: {
            primary: cap.label,
            aliases: CAPABILITY_ALIASES[cap.capability] ?? [],
            secondary: [{ text: cap.description, weight: 0.6 }],
          },
          sortKey: cap.label,
        });
      }
      candidates.push({
        id: MOBILE_PHONE_CAPABILITY_ITEM.id,
        kind: "capability",
        item: MOBILE_PHONE_CAPABILITY_ITEM,
        fields: {
          primary: MOBILE_PHONE_CAPABILITY_ITEM.label,
          aliases: CAPABILITY_ALIASES.phone ?? [],
          secondary: [{ text: MOBILE_PHONE_CAPABILITY_ITEM.description, weight: 0.6 }],
        },
        sortKey: MOBILE_PHONE_CAPABILITY_ITEM.label,
      });

      // 2. Skills (unified @ includes skills, inserting `$skillName ` on pick)
      for (const skill of dedupeProviderSkillsByName(skills.filter(isProviderSkillUserInvocable))) {
        const displayName = skill.displayName ?? skill.name;
        const skillId = `skill:${skill.name}`;
        candidates.push({
          id: skillId,
          kind: "skill",
          item: {
            id: skillId,
            type: "skill",
            skill,
            label: displayName,
            description: skill.shortDescription ?? skill.description ?? "",
          },
          fields: buildMobileSkillSearchFields(skill),
          sortKey: displayName,
        });
      }

      // 3. Running apps (computer use targets)
      for (const appItem of matchComposerAppItems("", capabilityContext, computerUseApps ?? [])) {
        candidates.push({
          id: appItem.id,
          kind: "app",
          item: appItem,
          fields: {
            primary: appItem.label,
            aliases: appItem.app ? [appItem.app.id] : [],
            secondary: [{ text: appItem.description, weight: 0.5 }],
          },
          sortKey: appItem.label,
        });
      }

      // 4. Threads (supports multi-token queries & empty `@thread:` listing)
      if (environmentId) {
        for (const shell of threadShells) {
          if (
            shell.environmentId !== environmentId &&
            !verifiedThreadHosts.has(shell.environmentId)
          ) {
            continue;
          }
          if (shell.environmentId === environmentId && shell.id === currentThreadId) continue;
          if (shell.archivedAt !== null) continue;
          if (shell.lineage.relationshipToParent === "subagent") continue;
          const title = shell.title.trim() || String(shell.id);
          const updatedMs = Date.parse(shell.updatedAt);
          const threadItem: ComposerCommandItem = {
            id: `thread:${shell.environmentId}:${shell.id}`,
            type: "thread",
            thread: { environmentId: shell.environmentId, threadId: shell.id },
            label: title,
            description:
              shell.environmentId === environmentId
                ? "Thread"
                : `Thread · ${verifiedThreadHosts.get(shell.environmentId)}`,
          };
          candidates.push({
            id: threadItem.id,
            kind: "thread",
            item: threadItem,
            fields: {
              primary: title,
              secondary: [{ text: String(shell.id), weight: 0.5 }],
            },
            sortKey: title,
            ...(Number.isFinite(updatedMs) ? { recencyMs: updatedMs } : {}),
          });
        }
      }

      // 5. Workspace files & folders
      const pathScope = Hash.string(JSON.stringify([environmentId, projectCwd]));
      for (const entry of pathSearch.entries) {
        const parts = entry.path.normalize("NFC").split("/");
        const label = parts[parts.length - 1] ?? entry.path;
        const description = parts.length > 1 ? parts.slice(0, -1).join("/") : "";
        const pathItem: ComposerCommandItem = {
          id: `path:${pathScope}:${entry.path}`,
          type: "path",
          path: entry.path,
          kind: entry.kind,
          label,
          description,
        };
        candidates.push({
          id: pathItem.id,
          kind: "file",
          item: pathItem,
          fields: {
            primary: label,
            secondary: [{ text: entry.path, weight: 0.5 }],
          },
          sortKey: entry.path,
        });
      }

      // 6. Models (only for unprefixed queries with >= 2 chars, matching desktop)
      if (
        parsedMention.prefix === null &&
        parsedMention.query.trim().length >= MIN_MODEL_MENTION_QUERY_LENGTH
      ) {
        for (const modelItem of buildComposerModelItems(
          modelOptions,
          parsedMention.query,
          modelProviders,
        )) {
          candidates.push({
            id: modelItem.id,
            kind: "model",
            item: modelItem,
            fields: {
              primary: modelItem.label,
              aliases: [modelItem.option.selection.model],
              secondary: [{ text: modelItem.description, weight: 0.55 }],
            },
            sortKey: modelItem.label,
          });
        }
      }

      return rankMobileUnifiedMentions({
        parsed: parsedMention,
        candidates,
        getUsage: getMobileMentionUsage,
        now,
      }).map(({ section, item }) => ({ ...item, section }));
    }

    return [];
  })();

  const onSelect = (item: ComposerCommandItem) => {
    if (!trigger) return;
    if (item.type === "skill-harness-group") {
      setExpandedOtherHarnesses((prev) => {
        const next = new Set(prev);
        if (next.has(item.harness)) {
          next.delete(item.harness);
        } else {
          next.add(item.harness);
        }
        return next;
      });
      return;
    }
    if (item.type === "category") {
      const result = replaceTriggerRangeCleanly(
        draftMessage,
        trigger.rangeStart,
        trigger.rangeEnd,
        item.prefix,
        { appendSpace: false, swallowTrailingSpace: false },
      );
      setSelection({ start: result.cursor, end: result.cursor });
      onChangeDraftMessage(result.text);
      return;
    }
    const rawPickQuery =
      trigger.kind === "path"
        ? (parsedMention?.query ?? trigger.query)
        : trigger.kind === "slash-command"
          ? trigger.query.replace(/^\/+(?:skill:)?/i, "")
          : trigger.query;
    if (item.type === "phone-capability") {
      if (!ownerKey || trigger.kind !== "path") return;
      const record = {
        version: 1 as const,
        kind: "phone-capability",
        contextId: ComposerContextId.make("capability_phone"),
        label: "Phone",
        payload: { capability: "phone" },
      };
      const existing = getComposerDraftSnapshot(ownerKey).context?.records ?? [];
      const alreadyAttached = existing.some((entry) => entry.contextId === record.contextId);
      if (!alreadyAttached && existing.length >= COMPOSER_CONTEXT_MAX_RECORDS) {
        Dialog.alert("Too many context items", "Remove some context from the draft and try again.");
        return;
      }
      const result = replaceTriggerRangeCleanly(
        draftMessage,
        trigger.rangeStart,
        trigger.rangeEnd,
        formatComposerContextReference(record),
        { appendSpace: true },
      );
      recordMobileMentionPick(item.id, rawPickQuery);
      onChangeDraftMessage(result.text);
      if (!alreadyAttached)
        setComposerDraftContext(ownerKey, { version: 1, records: [...existing, record] });
      setSelection({ start: result.cursor, end: result.cursor });
      return;
    }
    if (item.type === "capability") {
      if (!ownerKey || trigger.kind !== "path") return;
      const { availability } = item;
      // Still checking: the typed text stays until the host answers.
      if (availability.state === "checking") return;
      if (availability.state === "unavailable") {
        if (availability.setup && environmentId !== null) {
          navigation.navigate("SettingsEnvironmentAgentBehavior", { environmentId });
          return;
        }
        Dialog.alert(
          gt("Computer use isn't ready"),
          availability.setup
            ? gt("{reason} On that computer, open Settings › Computer use to set it up.", { reason: availability.reason })
            : availability.reason,
        );
        return;
      }
      const record =
        item.app === undefined
          ? turnCapabilityContextRecord(item.capability)
          : appCapabilityContextRecord(item.app);
      const existing = getComposerDraftSnapshot(ownerKey).context?.records ?? [];
      const alreadyAttached = existing.some((entry) => entry.contextId === record.contextId);
      if (!alreadyAttached && existing.length >= COMPOSER_CONTEXT_MAX_RECORDS) {
        Dialog.alert("Too many context items", "Remove some context from the draft and try again.");
        return;
      }
      const result = replaceTriggerRangeCleanly(
        draftMessage,
        trigger.rangeStart,
        trigger.rangeEnd,
        formatComposerContextReference(record),
        { appendSpace: true },
      );
      recordMobileMentionPick(item.id, rawPickQuery);
      onChangeDraftMessage(result.text);
      if (!alreadyAttached)
        setComposerDraftContext(ownerKey, { version: 1, records: [...existing, record] });
      setSelection({ start: result.cursor, end: result.cursor });
      return;
    }
    if (item.type === "thread") {
      if (!ownerKey || trigger.kind !== "path") return;
      const shell = threadShells.find(
        (candidate) =>
          candidate.environmentId === item.thread.environmentId &&
          candidate.id === item.thread.threadId,
      );
      if (!shell) return;
      const host =
        item.thread.environmentId === environmentId
          ? undefined
          : verifiedThreadHosts.get(item.thread.environmentId);
      if (item.thread.environmentId !== environmentId && host === undefined) return;
      const record = {
        ...threadComposerContext(item.thread, shell.title),
        ...(host ? { host } : {}),
      };
      const existing = getComposerDraftSnapshot(ownerKey).context?.records ?? [];
      const alreadyAttached = existing.some((entry) => entry.contextId === record.contextId);
      if (!alreadyAttached && existing.length >= COMPOSER_CONTEXT_MAX_RECORDS) {
        Dialog.alert("Too many context items", "Remove some context from the draft and try again.");
        return;
      }
      const result = replaceTriggerRangeCleanly(
        draftMessage,
        trigger.rangeStart,
        trigger.rangeEnd,
        formatComposerContextReference(record),
        { appendSpace: true },
      );
      recordMobileMentionPick(item.id, rawPickQuery);
      onChangeDraftMessage(result.text);
      if (!alreadyAttached) {
        const draft = getComposerDraftSnapshot(ownerKey);
        setComposerDraftContext(ownerKey, {
          version: 1,
          records: [...(draft.context?.records ?? []), record],
        });
      }
      setSelection({ start: result.cursor, end: result.cursor });
      return;
    }
    if (item.type === "pull-request") {
      if (
        !ownerKey ||
        trigger.kind !== "pull-request" ||
        !items.some((candidate) => candidate.id === item.id)
      )
        return;
      const record = pullRequestComposerContext(item.pullRequest, uuidv4());
      if (
        (getComposerDraftSnapshot(ownerKey).context?.records.length ?? 0) >=
        COMPOSER_CONTEXT_MAX_RECORDS
      ) {
        Dialog.alert("Too many context items", "Remove some context from the draft and try again.");
        return;
      }
      const result = replaceTriggerRangeCleanly(
        draftMessage,
        trigger.rangeStart,
        trigger.rangeEnd,
        formatComposerContextReference(record),
        { appendSpace: true },
      );
      onChangeDraftMessage(result.text);
      const draft = getComposerDraftSnapshot(ownerKey);
      setComposerDraftContext(ownerKey, {
        version: 1,
        records: [...(draft.context?.records ?? []), record],
      });
      setSelection({ start: result.cursor, end: result.cursor });
      return;
    }

    const builtInAction =
      item.type === "slash-command" && item.command === "model"
        ? onOpenModelPicker
        : item.type === "slash-command" && item.command === "status"
          ? onShowStatus
          : item.type === "slash-command" && item.command === "board"
            ? onOpenBoard
            : item.type === "provider-slash-command" && item.command.name === USAGE_LIMITS_COMMAND.name
              ? onUsageLimits
              : undefined;
    if (builtInAction) {
      const cleared = replaceTriggerRangeCleanly(
        draftMessage,
        trigger.rangeStart,
        trigger.rangeEnd,
        "",
        { appendSpace: false, swallowTrailingSpace: true },
      );
      setSelection({ start: cleared.cursor, end: cleared.cursor });
      onChangeDraftMessage(cleared.text);
      builtInAction();
      return;
    }

    if (item.type === "skill" || item.type === "path" || item.type === "model") {
      recordMobileMentionPick(item.id, rawPickQuery);
    }

    const result = resolveComposerCommandSelection({
      draftMessage,
      trigger,
      item,
      allowInteractionMode:
        onUpdateInteractionMode !== undefined && providerOffersPlan(selectedProviderStatus),
    });
    setSelection({ start: result.cursor, end: result.cursor });
    onChangeDraftMessage(result.text);
    if (result.interactionMode !== null) {
      onUpdateInteractionMode?.(result.interactionMode);
    }
    if (result.fork) onFork?.();
    if (result.clear) onClear?.();
  };

  const fileSearchError = shouldSearchFiles ? pathSearch.error : null;
  const isAppPrefix = trigger?.kind === "path" && parsedMention?.prefix === "app";
  const appCapabilityAvailability = isAppPrefix
    ? turnCapabilityAvailability("computer-use", capabilityContext)
    : null;
  const appUnavailableError = isAppPrefix
    ? appCapabilityAvailability?.state === "unavailable"
      ? appCapabilityAvailability.reason
      : computerUseAppsQuery.error
    : null;

  return {
    selection,
    onSelectionChange,
    trigger,
    items,
    skills,
    isLoading:
      trigger?.kind === "pull-request"
        ? pullRequestSearch.isPending
        : trigger?.kind === "path"
          ? (shouldSearchFiles && pathSearch.isPending) ||
            (shouldSearchThreads && threadSearch.isPending) ||
            (isAppPrefix &&
              (computerUseAppsQuery.isPending || appCapabilityAvailability?.state === "checking"))
          : false,
    error:
      trigger?.kind === "pull-request"
        ? pullRequestProjectId === null ||
          pullRequestRepository === null ||
          pullRequestSearch.noRepository
          ? "Pull requests are unavailable for this project."
          : pullRequestSearch.error
        : trigger?.kind === "path"
          ? fileSearchError
            ? fileSearchError
            : appUnavailableError
              ? appUnavailableError
              : shouldSearchThreads && threadSearch.failed
                ? "Couldn't search threads."
                : null
          : null,
    onSelect,
    dismiss,
    onRetrySearch: fileSearchError ? pathSearch.refresh : undefined,
  };
}
