import { computeProactiveSnoozeUntilMs, type ProactiveSnoozePreset } from "@goat2/client";
import { MAIN_BOT_ID, ThreadId, type EnvironmentId } from "@goat2/contracts";
import { useEffect, useState } from "react";
import { Pressable, ScrollView, Text, TextInput, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import type { ThreadSelection } from "./goatBotScreenProps";
import {
  discardProactiveDraft,
  dismissProactiveBriefing,
  hasActiveProactiveSocket,
  markProactiveBriefingRead,
  matchesProactiveBotId,
  muteProactiveSource,
  prepareProactiveDraftSend,
  refreshProactiveBriefings,
  sendProactiveDraftConfirmed,
  snoozeProactiveItem,
  useMobileProactiveState,
  type ProactiveBriefing,
  type ProactiveBriefingItem,
  type ProactiveDraft,
  type ProactiveDraftApprovalChallenge,
} from "./proactiveClient";

interface DraftModalState {
  readonly draftId: string;
  readonly draft: ProactiveDraft | null;
  readonly item: ProactiveBriefingItem;
  readonly text: string;
  readonly preparing: boolean;
  readonly sending: boolean;
  readonly challenge: ProactiveDraftApprovalChallenge | null;
  readonly error: string | null;
}

function findUnreadBriefing(
  latest: ProactiveBriefing | undefined,
  briefings: ReadonlyArray<ProactiveBriefing>,
  botId: string,
): ProactiveBriefing | null {
  if (latest && latest.status === "unread" && matchesProactiveBotId(latest.botId, botId)) {
    return latest;
  }
  return (
    briefings.find(
      (entry) => entry.status === "unread" && matchesProactiveBotId(entry.botId, botId),
    ) ?? null
  );
}

function triggerLabel(triggerKind: string, gt: SafeGTFn): string {
  if (triggerKind === "schedule") return gt("Scheduled");
  if (triggerKind === "event") return gt("Event");
  return gt("Manual");
}

export function MobileProactiveBriefingCard({
  environmentId,
  botId = MAIN_BOT_ID,
  onSelectThread,
}: {
  readonly environmentId: EnvironmentId | null;
  readonly botId?: string;
  readonly onSelectThread: (thread: ThreadSelection) => void;
}) {
  const gt = useSafeGT();
  const state = useMobileProactiveState(environmentId);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [expandedWhy, setExpandedWhy] = useState<ReadonlySet<string>>(() => new Set());
  const [snoozeOpenFor, setSnoozeOpenFor] = useState<string | null>(null);
  const [showAllItems, setShowAllItems] = useState(false);
  const [draftModal, setDraftModal] = useState<DraftModalState | null>(null);
  const [hydratedBriefingId, setHydratedBriefingId] = useState<string | null>(null);

  const briefing = findUnreadBriefing(state.status?.latestBriefing, state.briefings, botId);
  const briefingId = briefing?.id ?? null;

  // oxlint-disable-next-line goat/react-effect-budget -- fetches unread proactive briefings and pending draft details when connected.
  useEffect(() => {
    if (environmentId === null || !state.connected || !hasActiveProactiveSocket(environmentId)) {
      return;
    }
    if (hydratedBriefingId === (briefingId ?? "__initial__")) {
      return;
    }
    setHydratedBriefingId(briefingId ?? "__initial__");
    void refreshProactiveBriefings(environmentId, 10);
  }, [environmentId, state.connected, briefingId, hydratedBriefingId]);

  if (environmentId === null || briefing === null) {
    return null;
  }

  const visibleItems = showAllItems ? briefing.items : briefing.items.slice(0, 3);
  const hiddenCount = Math.max(0, briefing.items.length - visibleItems.length);

  const toggleWhy = (causeKey: string) => {
    setExpandedWhy((current) => {
      const next = new Set(current);
      if (next.has(causeKey)) next.delete(causeKey);
      else next.add(causeKey);
      return next;
    });
  };

  const handleDismiss = async () => {
    if (busyKey !== null) return;
    setBusyKey(`dismiss:${briefing.id}`);
    setActionError(null);
    const res = await dismissProactiveBriefing(environmentId, briefing.id);
    setBusyKey(null);
    if (!res.ok) setActionError(res.message);
  };

  const handleOpenThread = (item: ProactiveBriefingItem) => {
    if (!item.threadId) return;
    void markProactiveBriefingRead(environmentId, briefing.id);
    onSelectThread({
      environmentId,
      id: ThreadId.make(item.threadId),
    });
  };

  const handleOpenPr = async (item: ProactiveBriefingItem) => {
    if (!item.externalUrl) return;
    const opened = await tryOpenExternalUrl(item.externalUrl, "external-link");
    if (!opened) {
      setActionError(gt("Could not open link."));
    }
  };

  const handleSnooze = async (item: ProactiveBriefingItem, preset: ProactiveSnoozePreset) => {
    if (busyKey !== null) return;
    setBusyKey(`snooze:${item.causeKey}`);
    setActionError(null);
    const untilMs = computeProactiveSnoozeUntilMs(Date.now(), preset);
    const res = await snoozeProactiveItem(environmentId, item.causeKey, untilMs);
    setBusyKey(null);
    setSnoozeOpenFor(null);
    if (!res.ok) setActionError(res.message);
  };

  const handleMute = async (item: ProactiveBriefingItem) => {
    if (busyKey !== null) return;
    setBusyKey(`mute:${item.causeKey}`);
    setActionError(null);
    const res = await muteProactiveSource(
      environmentId,
      item.sourceKind,
      item.muteSourceId,
      true,
    );
    setBusyKey(null);
    if (!res.ok) setActionError(res.message);
  };

  const openDraftConfirmation = async (item: ProactiveBriefingItem) => {
    if (!item.draftId) return;
    const draftId = item.draftId;
    const existingDraft = state.draftsById.get(draftId) ?? null;
    setActionError(null);
    setDraftModal({
      draftId,
      draft: existingDraft,
      item,
      text: existingDraft?.draftText ?? "",
      preparing: true,
      sending: false,
      challenge: null,
      error: null,
    });

    const prep = await prepareProactiveDraftSend(environmentId, draftId);
    if (!prep.ok) {
      setDraftModal((current) =>
        current && current.draftId === draftId
          ? { ...current, preparing: false, error: prep.message }
          : current,
      );
      return;
    }

    const challenge = prep.data.draftChallenge ?? null;
    if (!challenge) {
      setDraftModal((current) =>
        current && current.draftId === draftId
          ? {
              ...current,
              preparing: false,
              error: gt("Host did not return a draft approval challenge."),
            }
          : current,
      );
      return;
    }

    setDraftModal((current) => {
      if (!current || current.draftId !== draftId) return current;
      return {
        ...current,
        preparing: false,
        challenge,
        error: null,
      };
    });
  };

  const handleSendDraft = async () => {
    if (!draftModal || !draftModal.challenge || draftModal.sending) return;
    const trimmed = draftModal.text.trim();
    if (trimmed.length === 0) {
      setDraftModal({ ...draftModal, error: gt("Reply message cannot be empty.") });
      return;
    }
    const { draftId, challenge } = draftModal;
    setDraftModal({ ...draftModal, sending: true, error: null });
    const res = await sendProactiveDraftConfirmed(environmentId, {
      draftId,
      approvalNonce: challenge.approvalNonce,
      expectedChannelId: challenge.channelId,
      expectedThreadTs: challenge.threadTs,
      text: trimmed,
    });
    if (!res.ok) {
      setDraftModal((current) =>
        current && current.draftId === draftId
          ? { ...current, sending: false, error: res.message }
          : current,
      );
      return;
    }
    setDraftModal(null);
  };

  const handleDiscardDraft = async () => {
    if (!draftModal || draftModal.sending) return;
    const { draftId } = draftModal;
    setDraftModal({ ...draftModal, sending: true, error: null });
    const res = await discardProactiveDraft(environmentId, draftId);
    if (!res.ok) {
      setDraftModal((current) =>
        current && current.draftId === draftId
          ? { ...current, sending: false, error: res.message }
          : current,
      );
      return;
    }
    setDraftModal(null);
  };

  return (
    <View
      testID="mobile-proactive-briefing-card"
      className="mx-3 my-2 gap-2.5 rounded-[14px] border border-border bg-card p-3.5"
    >
      <View className="flex-row items-center justify-between gap-2">
        <View className="flex-row items-center gap-2">
          <View className="h-2 w-2 rounded-full bg-update-foreground" />
          <Text className="text-xs font-goat-semibold text-update-foreground">
            {briefing.kind === "morning_briefing"
              ? gt("Morning briefing")
              : gt("Contextual nudge")}
          </Text>
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Dismiss briefing")}
          disabled={busyKey !== null}
          onPress={() => void handleDismiss()}
          className="min-h-[44px] min-w-[44px] items-center justify-center rounded-lg px-2.5 active:opacity-70"
        >
          <Text className="text-xs font-goat-medium text-foreground-muted">
            {gt("Dismiss")}
          </Text>
        </Pressable>
      </View>

      <Text className="text-sm font-goat-semibold text-foreground">{briefing.title}</Text>
      {briefing.summary.trim().length > 0 ? (
        <Text className="text-xs text-foreground-muted">{briefing.summary}</Text>
      ) : null}

      {visibleItems.map((item) => {
        const draftRecord = item.draftId ? state.draftsById.get(item.draftId) : undefined;
        const canDraftReply =
          Boolean(item.draftId) &&
          draftRecord?.status !== "sent" &&
          draftRecord?.status !== "discarded";
        const isWhyOpen = expandedWhy.has(item.causeKey);
        const isSnoozeOpen = snoozeOpenFor === item.causeKey;
        const hasOpenThread = Boolean(item.threadId);
        const hasOpenPr = Boolean(item.externalUrl);

        return (
          <View
            key={item.causeKey}
            className="gap-2 rounded-xl border border-border-subtle bg-subtle p-3"
          >
            <View className="flex-row items-center justify-between gap-2">
              <Text className="text-xs font-goat-medium text-foreground-muted">
                {item.sourceLabel}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ expanded: isWhyOpen }}
                onPress={() => toggleWhy(item.causeKey)}
                className="min-h-[44px] justify-center px-2 active:opacity-70"
              >
                <Text className="text-xs font-goat-medium text-foreground-muted">
                  {gt("Why this fired")}
                </Text>
              </Pressable>
            </View>

            <Text className="text-sm font-goat-medium text-foreground">{item.title}</Text>
            {item.summary.trim().length > 0 ? (
              <Text className="text-xs text-foreground-muted">{item.summary}</Text>
            ) : null}

            {isWhyOpen ? (
              <View className="gap-1 rounded-lg border border-border bg-card p-2.5">
                <Text className="text-xs text-foreground">{item.whySurfaced}</Text>
                <Text className="text-xs text-foreground-muted">
                  {gt("Trigger: {trigger}", {
                    trigger: triggerLabel(briefing.provenance.triggerKind, gt),
                  })}
                </Text>
                {briefing.provenance.sourcesScanned.length > 0 ? (
                  <Text className="text-xs text-foreground-muted">
                    {gt("Sources: {sources}", {
                      sources: briefing.provenance.sourcesScanned.join(", "),
                    })}
                  </Text>
                ) : null}
                {briefing.provenance.incompleteSources.length > 0 ? (
                  <Text className="text-xs text-warning-foreground">
                    {gt("Incomplete: {sources}", {
                      sources: briefing.provenance.incompleteSources.join(", "),
                    })}
                  </Text>
                ) : null}
              </View>
            ) : null}

            <View className="flex-row flex-wrap gap-2">
              {hasOpenThread ? (
                <Pressable
                  accessibilityRole="button"
                  onPress={() => handleOpenThread(item)}
                  className="min-h-[44px] justify-center rounded-lg bg-primary px-3.5 active:opacity-80"
                >
                  <Text className="text-xs font-goat-semibold text-primary-foreground">
                    {gt("Open thread")}
                  </Text>
                </Pressable>
              ) : null}

              {hasOpenPr ? (
                <Pressable
                  accessibilityRole="button"
                  onPress={() => void handleOpenPr(item)}
                  className={
                    hasOpenThread
                      ? "min-h-[44px] justify-center rounded-lg border border-border bg-card px-3.5 active:opacity-70"
                      : "min-h-[44px] justify-center rounded-lg bg-primary px-3.5 active:opacity-80"
                  }
                >
                  <Text
                    className={
                      hasOpenThread
                        ? "text-xs font-goat-medium text-foreground"
                        : "text-xs font-goat-semibold text-primary-foreground"
                    }
                  >
                    {gt("Open PR")}
                  </Text>
                </Pressable>
              ) : null}

              {canDraftReply ? (
                <Pressable
                  accessibilityRole="button"
                  onPress={() => void openDraftConfirmation(item)}
                  className={
                    hasOpenThread || hasOpenPr
                      ? "min-h-[44px] justify-center rounded-lg border border-border bg-card px-3.5 active:opacity-70"
                      : "min-h-[44px] justify-center rounded-lg bg-primary px-3.5 active:opacity-80"
                  }
                >
                  <Text
                    className={
                      hasOpenThread || hasOpenPr
                        ? "text-xs font-goat-medium text-foreground"
                        : "text-xs font-goat-semibold text-primary-foreground"
                    }
                  >
                    {gt("Draft reply")}
                  </Text>
                </Pressable>
              ) : null}

              <Pressable
                accessibilityRole="button"
                accessibilityState={{ expanded: isSnoozeOpen }}
                disabled={busyKey !== null}
                onPress={() => setSnoozeOpenFor(isSnoozeOpen ? null : item.causeKey)}
                className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3 active:opacity-70"
              >
                <Text className="text-xs font-goat-medium text-foreground">{gt("Snooze")}</Text>
              </Pressable>

              <Pressable
                accessibilityRole="button"
                disabled={busyKey !== null}
                onPress={() => void handleMute(item)}
                className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3 active:opacity-70"
              >
                <Text className="text-xs font-goat-medium text-foreground">{gt("Mute")}</Text>
              </Pressable>
            </View>

            {isSnoozeOpen ? (
              <View className="flex-row flex-wrap gap-2 pt-1">
                <Pressable
                  accessibilityRole="button"
                  disabled={busyKey !== null}
                  onPress={() => void handleSnooze(item, "1h")}
                  className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3 active:opacity-70"
                >
                  <Text className="text-xs text-foreground">{gt("1 hour")}</Text>
                </Pressable>
                <Pressable
                  accessibilityRole="button"
                  disabled={busyKey !== null}
                  onPress={() => void handleSnooze(item, "4h")}
                  className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3 active:opacity-70"
                >
                  <Text className="text-xs text-foreground">{gt("4 hours")}</Text>
                </Pressable>
                <Pressable
                  accessibilityRole="button"
                  disabled={busyKey !== null}
                  onPress={() => void handleSnooze(item, "tomorrow_morning")}
                  className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3 active:opacity-70"
                >
                  <Text className="text-xs text-foreground">{gt("Tomorrow morning")}</Text>
                </Pressable>
              </View>
            ) : null}
          </View>
        );
      })}

      {hiddenCount > 0 ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => setShowAllItems(true)}
          className="min-h-[44px] items-center justify-center rounded-lg border border-border bg-subtle px-3 active:opacity-70"
        >
          <Text className="text-xs font-goat-medium text-foreground">
            {gt("Show {count} more", { count: hiddenCount })}
          </Text>
        </Pressable>
      ) : null}

      {actionError ? (
        <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
          {actionError}
        </Text>
      ) : null}

      <AdaptiveSheetContainer
        className="flex-1 bg-screen"
        visible={draftModal !== null}
        animationType="slide"
        presentationStyle="pageSheet"
        onRequestClose={() => {
          if (!draftModal?.sending) setDraftModal(null);
        }}
      >
        {draftModal ? (
          <View className="flex-1 bg-screen px-5 pb-8 pt-6">
            <View className="flex-row items-center justify-between gap-3 pb-4">
              <Text accessibilityRole="header" className="text-lg font-goat-semibold text-foreground">
                {gt("Draft reply")}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Close draft reply")}
                disabled={draftModal.sending}
                onPress={() => setDraftModal(null)}
                className="min-h-[44px] justify-center px-3 active:opacity-70"
              >
                <Text className="text-sm font-goat-medium text-foreground-muted">
                  {gt("Close")}
                </Text>
              </Pressable>
            </View>

            <ScrollView className="flex-1" contentContainerClassName="gap-3 pb-4">
              <Text className="text-xs font-goat-medium text-foreground-muted">
                {draftModal.draft?.platform === "discord"
                  ? gt("Discord channel: {channel}", {
                      channel:
                        draftModal.draft.channelName ||
                        draftModal.challenge?.channelId ||
                        draftModal.item.sourceLabel,
                    })
                  : gt("Slack channel: {channel}", {
                      channel:
                        draftModal.draft?.channelName ||
                        draftModal.challenge?.channelId ||
                        draftModal.item.sourceLabel,
                    })}
              </Text>

              {draftModal.draft?.sourceExcerpt ? (
                <View className="gap-1 rounded-xl border border-border bg-subtle p-3">
                  <Text className="text-xs font-goat-medium text-foreground-muted">
                    {draftModal.draft.authorLabel}
                  </Text>
                  <Text className="text-xs text-foreground">{draftModal.draft.sourceExcerpt}</Text>
                </View>
              ) : null}

              <View className="rounded-xl border border-border bg-subtle px-3 py-2.5">
                <Text className="text-xs text-foreground-muted">
                  {gt("Never sent automatically. Review and edit before sending.")}
                </Text>
              </View>

              <TextInput
                multiline
                accessibilityLabel={gt("Draft reply message")}
                value={draftModal.text}
                editable={!draftModal.sending}
                onChangeText={(text) =>
                  setDraftModal((current) => (current ? { ...current, text } : current))
                }
                placeholder={gt("Write your reply...")}
                className="min-h-[140px] rounded-xl border border-input-border bg-input p-3 text-sm text-foreground"
              />

              {draftModal.preparing ? (
                <Text className="text-xs text-foreground-muted">
                  {gt("Preparing approval check...")}
                </Text>
              ) : null}

              {draftModal.error ? (
                <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
                  {draftModal.error}
                </Text>
              ) : null}
            </ScrollView>

            <View className="flex-row gap-3 pt-3">
              <Pressable
                accessibilityRole="button"
                disabled={draftModal.sending}
                onPress={() => void handleDiscardDraft()}
                className="min-h-[44px] items-center justify-center rounded-xl border border-border bg-subtle px-4 active:opacity-70"
              >
                <Text className="text-sm font-goat-medium text-foreground">{gt("Discard")}</Text>
              </Pressable>

              <Pressable
                accessibilityRole="button"
                disabled={
                  draftModal.preparing ||
                  draftModal.sending ||
                  draftModal.challenge === null ||
                  draftModal.text.trim().length === 0
                }
                onPress={() => void handleSendDraft()}
                className="min-h-[44px] flex-1 items-center justify-center rounded-xl bg-primary px-4 active:opacity-80"
              >
                <Text className="text-sm font-goat-semibold text-primary-foreground">
                  {draftModal.sending ? gt("Sending...") : gt("Send reply")}
                </Text>
              </Pressable>
            </View>
          </View>
        ) : null}
      </AdaptiveSheetContainer>
    </View>
  );
}
