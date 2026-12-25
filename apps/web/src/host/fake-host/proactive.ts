// In-memory FakeHost state and command handler for Proactive Bot Activity Memory & Briefings.
// Mirrors `crates/goat2-host-bot/src/bot/proactive/engine.rs` for demo scenes and Vitest tests.
import type {
  ProactiveAction,
  ProactiveActionResult,
  ProactiveAuditEntry,
  ProactiveAuditOutcome,
  ProactiveBotSettings,
  ProactiveBriefing,
  ProactiveBriefingItem,
  ProactiveDraft,
  ProactiveDraftApprovalChallenge,
  ProactiveStatusSnapshot,
  ProactiveTriggerKind,
} from "@goat2/contracts-rs";
import { DEFAULT_PROACTIVE_BOT_SETTINGS, sha256HexUtf8 } from "@goat2/client";

export interface FakeProactiveCommandOutcome {
  readonly ok: true;
  readonly result: ProactiveActionResult;
  readonly nextSettings?: ProactiveBotSettings;
  readonly emitStatus?: boolean;
  readonly emitSettings?: boolean;
}

export interface FakeProactiveCommandError {
  readonly ok: false;
  readonly code: "invalid_request" | "not_allowed";
  readonly message: string;
}

export class FakeProactiveStore {
  briefings: ProactiveBriefing[] = [];
  drafts: ProactiveDraft[] = [];
  audit: ProactiveAuditEntry[] = [];
  snoozedCauses = new Map<string, number>();
  challenges = new Map<string, ProactiveDraftApprovalChallenge>();
  discordToken: string | null = null;
  lastRunAtMs: number | undefined = undefined;
  lastOutcome: ProactiveAuditOutcome | undefined = undefined;
  dailyTokensUsed = 0;
  private seq = 0;
  private auditSeq = 0;

  hasActivity(settings: ProactiveBotSettings): boolean {
    return (
      settings.enabled ||
      this.briefings.length > 0 ||
      this.drafts.length > 0 ||
      this.audit.length > 0 ||
      this.discordToken !== null
    );
  }

  statusSnapshot(settings: ProactiveBotSettings, nowMs: number): ProactiveStatusSnapshot {
    const unreadBriefings = this.briefings.filter((b) => b.status === "unread").length;
    const pendingDrafts = this.drafts.filter((d) => d.status === "pending").length;
    const latestBriefing =
      this.briefings.find((b) => b.status === "unread") ??
      this.briefings.find((b) => b.status !== "dismissed");
    const pausedByDeadline =
      settings.pausedUntilMs !== undefined && settings.pausedUntilMs > nowMs;
    const nextBriefingAtMs =
      settings.enabled && !settings.paused && !pausedByDeadline && settings.morningBriefingEnabled
        ? computeNextBriefingMs(nowMs, settings.morningBriefingTime)
        : undefined;
    return {
      enabled: settings.enabled,
      paused: settings.paused,
      ...(settings.pausedUntilMs !== undefined ? { pausedUntilMs: settings.pausedUntilMs } : {}),
      ...(nextBriefingAtMs !== undefined ? { nextBriefingAtMs } : {}),
      ...(this.lastRunAtMs !== undefined ? { lastRunAtMs: this.lastRunAtMs } : {}),
      ...(this.lastOutcome !== undefined ? { lastOutcome: this.lastOutcome } : {}),
      unreadBriefings,
      pendingDrafts,
      dailyTokensUsed: this.dailyTokensUsed,
      dailyTokenBudget: settings.dailyTokenBudget,
      discordTokenConfigured: this.discordToken !== null,
      ...(latestBriefing ? { latestBriefing } : {}),
    };
  }

  seedDemoBriefing(
    settings: ProactiveBotSettings,
    nowMs: number,
    botId: string,
    demoThreadId: string,
    triggerKind: ProactiveTriggerKind = "schedule",
  ): ProactiveBriefing | null {
    const id = `brf_demo_${++this.seq}`;
    const draftId = `drf_demo_${this.seq}`;
    const firingId = `${triggerKind}:${botId}:demo-${this.seq}`;

    const candidateItems: ProactiveBriefingItem[] = [
      {
        causeKey: `pr_status:goat-si/goat#4812:ci-fail-${this.seq}`,
        sourceKind: "github",
        urgency: "nudge",
        title: "PR #4812 checks failed on host-ws",
        summary: "Integration check failed on commit 8a2f1c; review requested from @jun.",
        sourceLabel: "goat-si/goat #4812",
        muteSourceId: "goat-si/goat",
        updatedAtMs: nowMs - 14 * 60_000,
        externalUrl: "https://github.com/goat-si/goat/pull/4812",
        repo: "goat-si/goat",
        whySurfaced: "CI status changed on an open PR you authored.",
      },
      {
        causeKey: `thread_needs_you:${demoThreadId}:v${this.seq}`,
        sourceKind: "threads",
        urgency: "digest",
        title: "Billing webhook retry thread needs input",
        summary: "Worker finished migration tests and is waiting for sign-off on retry backoff.",
        sourceLabel: "goat2",
        muteSourceId: "proj-goat",
        updatedAtMs: nowMs - 32 * 60_000,
        threadId: demoThreadId,
        projectId: "proj-goat",
        whySurfaced: "Thread moved to needs-you since the last briefing.",
      },
      {
        causeKey: `slack_highlight:C08RELEASE:1765421800.${this.seq}`,
        sourceKind: "slack",
        urgency: "nudge",
        title: "Staging freeze confirmation in #eng-releases",
        summary: "Mina asked whether the v2.4 migration check passes before the 16:00 freeze.",
        sourceLabel: "#eng-releases",
        muteSourceId: "slack:C08RELEASE",
        updatedAtMs: nowMs - 9 * 60_000,
        draftId,
        whySurfaced: "Passive read-only sweep flagged a release-freeze question; draft prepared privately.",
      },
      {
        causeKey: `github_release:goat-si/goat:v2.4.1-${this.seq}`,
        sourceKind: "github",
        urgency: "digest",
        title: "Release v2.4.1 is published",
        summary: "The installer is 18 MB smaller and includes the webhook retry fix.",
        sourceLabel: "goat-si/goat v2.4.1",
        muteSourceId: "goat-si/goat",
        updatedAtMs: nowMs - 50 * 60_000,
        externalUrl: "https://github.com/goat-si/goat/releases/tag/v2.4.1",
        repo: "goat-si/goat",
        whySurfaced: "A release shipped since the last briefing.",
        watch: { ruleId: "watch-release", kind: "keyword", settingsDeepLink: "/settings/bots-channels#proactive-briefings" },
      },
    ];

    const mutedRepos = new Set(settings.mutedRepos);
    const mutedChannels = new Set(settings.mutedChannels);
    const mutedProjects = new Set(settings.mutedProjects);
    const items = candidateItems.filter((entry) => {
      const snoozedUntil = this.snoozedCauses.get(entry.causeKey);
      if (snoozedUntil !== undefined && snoozedUntil > nowMs) return false;
      if (entry.sourceKind === "github" && mutedRepos.has(entry.muteSourceId)) return false;
      if (entry.sourceKind === "threads" && mutedProjects.has(entry.muteSourceId)) return false;
      if (
        (entry.sourceKind === "slack" || entry.sourceKind === "discord") &&
        mutedChannels.has(entry.muteSourceId)
      ) {
        return false;
      }
      return true;
    });

    if (items.length === 0) return null;

    if (items.some((entry) => entry.draftId === draftId)) {
      const draft: ProactiveDraft = {
        id: draftId,
        briefingId: id,
        platform: "slack",
        connectionId: "slack-demo-1",
        channelId: "C08RELEASE",
        channelName: "#eng-releases",
        threadTs: "1765421800.004200",
        authorLabel: "Mina",
        sourceExcerpt:
          "Can we verify whether the v2.4 migration script passes before the staging freeze at 16:00?",
        draftText:
          "Confirmed: the v2.4 migration checks passed on staging and will land before the 16:00 freeze.",
        status: "pending",
        createdAtMs: nowMs,
      };
      this.drafts.unshift(draft);
    }

    const briefing: ProactiveBriefing = {
      id,
      botId,
      kind: triggerKind === "event" ? "contextual_nudge" : "morning_briefing",
      triggerKind,
      firingId,
      createdAtMs: nowMs,
      title: "Morning Briefing",
      summary: `${items.length} updates across GitHub, Threads, and opted-in channels.`,
      items,
      provenance: {
        triggerKind,
        firingId,
        evaluatedAtMs: nowMs,
        timezone: settings.timezone ?? "UTC",
        sourcesScanned: ["threads", "github", "slack"],
        incompleteSources: [],
        tokenCostEst: 420,
        lateCatchUp: false,
      },
      status: "unread",
      tokenCostEst: 420,
    };

    this.briefings.unshift(briefing);
    this.dailyTokensUsed += briefing.tokenCostEst;
    this.lastRunAtMs = nowMs;
    this.lastOutcome = "surfaced";
    this.pushAudit({
      botId,
      runKind: briefing.kind,
      triggerKind,
      outcome: "surfaced",
      tokenCostEst: briefing.tokenCostEst,
      sources: briefing.provenance.sourcesScanned,
      detail: `Surfaced ${items.length} items.`,
      createdAtMs: nowMs,
    });
    return briefing;
  }

  seedDemoScene(
    currentSettings: ProactiveBotSettings,
    nowMs: number,
    botId: string,
    demoThreadId: string,
  ): ProactiveBotSettings {
    const nextSettings: ProactiveBotSettings = {
      ...DEFAULT_PROACTIVE_BOT_SETTINGS,
      ...currentSettings,
      enabled: true,
      sources: {
        ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources,
        ...currentSettings.sources,
        slackEnabled: true,
        slackChannelIds:
          currentSettings.sources.slackChannelIds.length > 0
            ? currentSettings.sources.slackChannelIds
            : ["C08RELEASE"],
      },
    };
    this.pushAudit({
      botId,
      runKind: "contextual_nudge",
      triggerKind: "event",
      outcome: "nothing_to_do",
      tokenCostEst: 0,
      sources: ["threads", "github"],
      detail: "Nothing changed since last check.",
      createdAtMs: nowMs - 45 * 60_000,
    });
    this.seedDemoBriefing(nextSettings, nowMs, botId, demoThreadId, "schedule");
    const at = (minutes: number) => nowMs - minutes * 60_000;
    this.pushAudit({
      botId,
      runKind: "contextual_nudge",
      triggerKind: "event",
      outcome: "surfaced",
      tokenCostEst: 0,
      sources: ["channel_change"],
      detail: "Started watching Slack #releases (chosen by GOAT)",
      createdAtMs: at(30),
    });
    return {
      ...nextSettings,
      mutedChannels: ["slack:C08SUPPORT"],
      sources: {
        ...nextSettings.sources,
        slackEnabled: true,
        slackChannelIds: ["C08RELEASE", "C08INCIDENT", "C08SUPPORT"],
        channelsChosen: ["slack"],
        watches: [
          { id: "watch_outage", terms: ["outage", "rollback"], muted: false, addedAtMs: at(20) },
          { id: "watch_feed", terms: ["release"], url: "https://example.com/blog/feed.xml", muted: false, addedAtMs: at(15), expiresAtMs: nowMs + 9 * 24 * 60 * 60_000 },
          { id: "watch_hiring", terms: ["hiring"], muted: true, addedAtMs: at(10) },
        ],
        channels: [
          { source: "slack", id: "C08RELEASE", connectionId: "studio", name: "releases", addedBy: "bot", addedAtMs: at(30) },
          { source: "slack", id: "C08INCIDENT", connectionId: "studio", name: "incidents", addedBy: "bot", addedAtMs: at(30) },
          { source: "slack", id: "C08SUPPORT", connectionId: "studio", name: "customer-support", addedBy: "person", addedAtMs: at(20) },
        ],
      },
    };
  }

  handleAction(
    action: ProactiveAction,
    settings: ProactiveBotSettings,
    nowMs: number,
    botId: string,
    demoThreadId: string,
  ): FakeProactiveCommandOutcome | FakeProactiveCommandError {
    switch (action.action) {
      case "get_status":
        return {
          ok: true,
          result: { status: this.statusSnapshot(settings, nowMs) },
        };

      case "list_briefings": {
        const limit = action.limit ?? 20;
        return {
          ok: true,
          result: {
            status: this.statusSnapshot(settings, nowMs),
            briefings: this.briefings.slice(0, limit),
            drafts: this.drafts.slice(0, limit),
          },
        };
      }

      case "run_now": {
        const pausedByDeadline =
          settings.pausedUntilMs !== undefined && settings.pausedUntilMs > nowMs;
        if (settings.paused || pausedByDeadline) {
          this.lastRunAtMs = nowMs;
          this.lastOutcome = "paused";
          this.pushAudit({
            botId,
            runKind: "morning_briefing",
            triggerKind: "manual",
            outcome: "paused",
            tokenCostEst: 0,
            sources: [],
            detail: "Proactive bot is paused.",
            createdAtMs: nowMs,
          });
          return {
            ok: true,
            result: {
              status: this.statusSnapshot(settings, nowMs),
              runOutcome: "paused",
              message: "Proactive bot is paused.",
            },
            emitStatus: true,
          };
        }

        const hasUnread = this.briefings.some((b) => b.status === "unread");
        if (hasUnread && action.forceIncludeRecent !== true) {
          this.lastRunAtMs = nowMs;
          this.lastOutcome = "nothing_to_do";
          this.pushAudit({
            botId,
            runKind: "morning_briefing",
            triggerKind: "manual",
            outcome: "nothing_to_do",
            tokenCostEst: 0,
            sources: ["threads", "github"],
            detail: "No new activity since last check.",
            createdAtMs: nowMs,
          });
          return {
            ok: true,
            result: {
              status: this.statusSnapshot(settings, nowMs),
              runOutcome: "nothing_to_do",
              message: "No new activity since last check.",
            },
            emitStatus: true,
          };
        }

        const created = this.seedDemoBriefing(settings, nowMs, botId, demoThreadId, "manual");
        if (!created) {
          this.lastRunAtMs = nowMs;
          this.lastOutcome = "nothing_to_do";
          this.pushAudit({
            botId,
            runKind: "morning_briefing",
            triggerKind: "manual",
            outcome: "nothing_to_do",
            tokenCostEst: 0,
            sources: ["threads", "github"],
            detail: "No new activity since last check.",
            createdAtMs: nowMs,
          });
          return {
            ok: true,
            result: {
              status: this.statusSnapshot(settings, nowMs),
              runOutcome: "nothing_to_do",
              message: "No new activity since last check.",
            },
            emitStatus: true,
          };
        }
        return {
          ok: true,
          result: {
            status: this.statusSnapshot(settings, nowMs),
            briefings: [created],
            runOutcome: "surfaced",
            message: `Surfaced ${created.items.length} updates.`,
          },
          emitStatus: true,
        };
      }

      case "dismiss_briefing": {
        this.briefings = this.briefings.map((b) =>
          b.id === action.briefingId ? { ...b, status: "dismissed" } : b,
        );
        return {
          ok: true,
          result: { status: this.statusSnapshot(settings, nowMs) },
          emitStatus: true,
        };
      }

      case "mark_briefing_read": {
        this.briefings = this.briefings.map((b) =>
          b.id === action.briefingId ? { ...b, status: "read" } : b,
        );
        return {
          ok: true,
          result: { status: this.statusSnapshot(settings, nowMs) },
          emitStatus: true,
        };
      }

      case "snooze_item": {
        if (action.untilMs <= nowMs) {
          return {
            ok: false,
            code: "invalid_request",
            message: "untilMs must be in the future",
          };
        }
        this.snoozedCauses.set(action.causeKey, action.untilMs);
        this.briefings = this.briefings.map((b) => {
          const remaining = b.items.filter((item) => item.causeKey !== action.causeKey);
          if (remaining.length === b.items.length) return b;
          return {
            ...b,
            items: remaining,
            status: remaining.length === 0 ? "read" : b.status,
          };
        });
        return {
          ok: true,
          result: { status: this.statusSnapshot(settings, nowMs) },
          emitStatus: true,
        };
      }

      case "add_watch":
      case "set_watch_muted":
      case "remove_watch": {
        const rules = settings.sources.watches ?? [];
        if (action.action === "add_watch" && !action.url && action.terms.length === 0) {
          return { ok: false, code: "invalid_request", message: "a rule needs words to watch or a web address" };
        }
        if (action.action !== "add_watch" && !rules.some((rule) => rule.id === action.watchId)) {
          return { ok: false, code: "not_allowed", message: "no rule has that id" };
        }
        const { action: _kind, ...fields } = action;
        const watches =
          action.action === "add_watch"
            ? [...rules, { ...(fields as Omit<typeof action, "action">), id: "watch_" + (nowMs + rules.length), muted: false, addedAtMs: nowMs }]
            : action.action === "remove_watch"
              ? rules.filter((rule) => rule.id !== action.watchId)
              : rules.map((rule) => (rule.id === action.watchId ? { ...rule, muted: action.muted } : rule));
        const next = { ...settings, sources: { ...settings.sources, watches } };
        return { ok: true, result: { status: this.statusSnapshot(next, nowMs) }, nextSettings: next, emitStatus: true, emitSettings: true };
      }

      case "mute_source": {
        const trimmed = action.sourceId.trim();
        if (!trimmed) {
          return {
            ok: false,
            code: "invalid_request",
            message: "sourceId must not be empty",
          };
        }
        const updateList = (list: readonly string[]): string[] =>
          action.muted
            ? list.includes(trimmed)
              ? [...list]
              : [...list, trimmed]
            : list.filter((entry) => entry !== trimmed);

        const nextSettings: ProactiveBotSettings =
          action.kind === "threads"
            ? { ...settings, mutedProjects: updateList(settings.mutedProjects) }
            : action.kind === "github"
              ? { ...settings, mutedRepos: updateList(settings.mutedRepos) }
              : { ...settings, mutedChannels: updateList(settings.mutedChannels) };

        if (action.muted) {
          this.briefings = this.briefings.map((b) => {
            const remaining = b.items.filter((item) => item.muteSourceId !== trimmed);
            if (remaining.length === b.items.length) return b;
            return {
              ...b,
              items: remaining,
              status: remaining.length === 0 ? "read" : b.status,
            };
          });
        }
        return {
          ok: true,
          nextSettings,
          result: {
            status: this.statusSnapshot(nextSettings, nowMs),
            message: `${action.muted ? "Muted" : "Unmuted"} ${trimmed} (${action.kind})`,
          },
          emitStatus: true,
          emitSettings: true,
        };
      }

      case "prepare_draft_send": {
        const draft = this.drafts.find((d) => d.id === action.draftId);
        if (!draft) {
          return { ok: false, code: "not_allowed", message: "Draft not found." };
        }
        if (draft.status !== "pending") {
          return {
            ok: false,
            code: "not_allowed",
            message: `Draft is no longer pending (${draft.status}).`,
          };
        }
        const challenge: ProactiveDraftApprovalChallenge = {
          draftId: draft.id,
          approvalNonce: `nonce_demo_${++this.seq}`,
          expiresAtMs: nowMs + 15 * 60_000,
          channelId: draft.channelId,
          ...(draft.threadTs !== undefined ? { threadTs: draft.threadTs } : {}),
        };
        this.challenges.set(draft.id, challenge);
        return {
          ok: true,
          result: { draftChallenge: challenge },
        };
      }

      case "send_draft": {
        const draftIndex = this.drafts.findIndex((d) => d.id === action.draftId);
        const draft = draftIndex >= 0 ? this.drafts[draftIndex] : undefined;
        if (!draft) {
          return { ok: false, code: "not_allowed", message: "Draft not found." };
        }
        if (draft.status !== "pending") {
          return { ok: false, code: "not_allowed", message: "draft_already_spent" };
        }
        const challenge = this.challenges.get(draft.id);
        if (
          !challenge ||
          challenge.approvalNonce !== action.approvalNonce ||
          nowMs > challenge.expiresAtMs
        ) {
          return { ok: false, code: "not_allowed", message: "Approval challenge expired or invalid." };
        }
        if (
          action.expectedChannelId !== draft.channelId ||
          (action.expectedThreadTs ?? undefined) !== (draft.threadTs ?? undefined)
        ) {
          return { ok: false, code: "not_allowed", message: "Draft target mismatch." };
        }
        if (
          action.text.trim().length === 0 ||
          sha256HexUtf8(action.text) !== action.approvedTextSha256
        ) {
          return { ok: false, code: "not_allowed", message: "draft_payload_mismatch" };
        }
        this.challenges.delete(draft.id);
        const updated: ProactiveDraft = {
          ...draft,
          draftText: action.text,
          status: "sent",
          spentAtMs: nowMs,
          externalMessageId: `msg_demo_${++this.seq}`,
        };
        this.drafts[draftIndex] = updated;
        return {
          ok: true,
          result: {
            status: this.statusSnapshot(settings, nowMs),
            draft: updated,
          },
          emitStatus: true,
        };
      }

      case "discard_draft": {
        this.challenges.delete(action.draftId);
        this.drafts = this.drafts.map((d) =>
          d.id === action.draftId ? { ...d, status: "discarded" } : d,
        );
        return {
          ok: true,
          result: { status: this.statusSnapshot(settings, nowMs) },
          emitStatus: true,
        };
      }

      case "update_discord_token": {
        const trimmed = action.token?.trim() ?? "";
        this.discordToken = trimmed.length > 0 ? trimmed : null;
        return {
          ok: true,
          result: {
            status: this.statusSnapshot(settings, nowMs),
            message:
              this.discordToken !== null
                ? "Discord passive bot token saved."
                : "Discord passive bot token cleared.",
          },
          emitStatus: true,
        };
      }

      case "list_audit": {
        const limit = action.limit ?? 50;
        return {
          ok: true,
          result: { audit: this.audit.slice(0, limit) },
        };
      }
    }
  }

  private pushAudit(entry: Omit<ProactiveAuditEntry, "id">): void {
    this.audit.unshift({ id: ++this.auditSeq, ...entry });
    if (this.audit.length > 200) this.audit.length = 200;
  }
}

function computeNextBriefingMs(nowMs: number, timeStr: string): number {
  const match = /^(\d{2}):(\d{2})$/.exec(timeStr.trim());
  const hours = match ? Number(match[1]) : 8;
  const minutes = match ? Number(match[2]) : 30;
  const next = new Date(nowMs);
  next.setHours(hours, minutes, 0, 0);
  if (next.getTime() <= nowMs) {
    next.setDate(next.getDate() + 1);
  }
  return next.getTime();
}
