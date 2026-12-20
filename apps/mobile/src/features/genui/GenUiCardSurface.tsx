import { useState, type ReactNode } from "react";
import { Pressable, View } from "react-native";
import type { GenUiCardSpec, GenUiStateValue } from "@goat2/contracts-rs";
import {
  createGenUiCardState,
  evaluateGenUiBindings,
  parseGenUiCard,
  reduceGenUiCardState,
  resolveGenUiIntent,
  type GenUiCardState,
  type GenUiResolvedIntent,
} from "@goat2/client/genui";

import { AppText } from "../../components/ui/AppText";
import { GenUiNodeView } from "./GenUiNodeView";
import type { GenUiCardCopy } from "./types";

export type { GenUiCardCopy } from "./types";


export interface GenUiCardProps {
  readonly code: string;
  readonly isFinal: boolean;
  readonly title?: string | undefined;
  readonly copy: GenUiCardCopy;
  readonly onIntent?: ((intent: GenUiResolvedIntent) => boolean | void) | undefined;
  /** Whether the screen can carry out an intent of this kind (send, submit, command, open file). */
  readonly canHandleIntentKind?: ((kind: GenUiResolvedIntent["kind"]) => boolean) | undefined;
  readonly fallback?: ReactNode;
}

/** Intent kinds the card carries out by itself. */
const CARD_LOCAL_INTENT_KINDS: ReadonlySet<string> = new Set([
  "set_state",
  "reset_state",
  "dismiss",
  "copy_text",
]);

export function GenUiCardSurface(props: GenUiCardProps) {
  const { code, isFinal, title, copy, onIntent, fallback, canHandleIntentKind } = props;
  const parsed = parseGenUiCard(code, { streaming: !isFinal });
  const [lastValid, setLastValid] = useState<{
    readonly code: string;
    readonly spec: GenUiCardSpec;
  } | null>(null);
  const [stateSlot, setStateSlot] = useState<{
    readonly cardId: string;
    readonly state: GenUiCardState;
  } | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  if (parsed.ok) {
    if (lastValid?.code !== code) setLastValid({ code, spec: parsed.spec });
  } else if (isFinal && lastValid !== null) {
    // A settled invalid payload must never resurrect the streaming preview.
    setLastValid(null);
  }
  const activeSpec = parsed.ok ? parsed.spec : !isFinal ? (lastValid?.spec ?? null) : null;

  if (!activeSpec) {
    if (isFinal) return <>{fallback ?? null}</>;
    return (
      <View testID="genui-card-skeleton" className="my-2 min-h-12 w-full justify-center rounded-2xl border border-border bg-card p-3">
        <AppText className="text-xs text-foreground-muted">
          {title?.trim() ? `${title.trim()} - ${copy.streamingLabel}` : copy.streamingLabel}
        </AppText>
      </View>
    );
  }

  const cardState =
    stateSlot?.cardId === activeSpec.cardId ? stateSlot.state : createGenUiCardState(activeSpec);
  const updateState = (state: GenUiCardState) => setStateSlot({ cardId: activeSpec.cardId, state });
  const evaluated = evaluateGenUiBindings(activeSpec, cardState);
  const interactive = isFinal;

  if (cardState.dismissed) {
    return (
      <View testID="genui-card-dismissed" className="my-2 min-h-12 w-full flex-row items-center justify-between gap-2 rounded-2xl border border-border bg-card px-3">
        <AppText className="min-w-0 flex-1 text-xs text-foreground-muted">
          {activeSpec.title ?? title ?? copy.dismissedLabel}
        </AppText>
        <Pressable
          testID="genui-card-restore"
          accessibilityRole="button"
          disabled={!interactive}
          className="min-h-12 min-w-12 items-center justify-center px-2"
          onPress={() => updateState({ ...cardState, dismissed: false })}
        >
          <AppText className="font-goat-medium text-xs text-foreground">{copy.restoreLabel}</AppText>
        </Pressable>
      </View>
    );
  }

  const handleStateChange = (key: string, value: GenUiStateValue) => {
    if (!interactive) return;
    updateState(reduceGenUiCardState(activeSpec, cardState, { type: "set", key, value }));
  };
  const handleCopyInline = (text: string) => {
    if (!interactive) return;
    const handled = onIntent?.({ kind: "copy_text", text });
    if (handled !== false) setFeedback(copy.copiedLabel);
  };
  const handleTriggerIntent = (intentId: string) => {
    if (!interactive) return;
    const resolved = resolveGenUiIntent(intentId, activeSpec, cardState);
    if (!resolved) return;
    if (resolved.kind === "set_state") {
      updateState(
        reduceGenUiCardState(activeSpec, cardState, {
          type: "set",
          key: resolved.stateKey,
          value: resolved.value,
        }),
      );
      return;
    }
    if (resolved.kind === "reset_state") {
      updateState(reduceGenUiCardState(activeSpec, cardState, { type: "reset" }));
      setFeedback(copy.resetLabel);
      return;
    }
    if (resolved.kind === "dismiss") {
      updateState(reduceGenUiCardState(activeSpec, cardState, { type: "dismiss" }));
      return;
    }
    const handled = onIntent?.(resolved);
    if (resolved.kind === "copy_text" && handled !== false) setFeedback(copy.copiedLabel);
  };

  const canTriggerIntent = (intentId: string): boolean => {
    const intents = activeSpec.intents;
    if (!intents || !Object.prototype.hasOwnProperty.call(intents, intentId)) return false;
    const kind = intents[intentId]?.kind;
    if (kind === undefined) return false;
    if (CARD_LOCAL_INTENT_KINDS.has(kind)) return true;
    return canHandleIntentKind?.(kind as GenUiResolvedIntent["kind"]) ?? true;
  };

  const headingTitle = activeSpec.title ?? title?.trim();
  return (
    <View testID={`genui-card-${activeSpec.cardId}`} className="my-2 w-full gap-3 self-stretch rounded-2xl border border-border bg-card p-3">
      {headingTitle || activeSpec.subtitle || activeSpec.dismissible ? (
        <View className="flex-row items-start justify-between gap-2">
          <View className="min-w-0 flex-1 gap-0.5">
            {headingTitle ? (
              <AppText className="font-goat-semibold text-base text-foreground">{headingTitle}</AppText>
            ) : null}
            {activeSpec.subtitle ? (
              <AppText className="text-xs text-foreground-muted">{activeSpec.subtitle}</AppText>
            ) : null}
          </View>
          {activeSpec.dismissible ? (
            <Pressable
              testID="genui-card-dismiss"
              accessibilityRole="button"
              accessibilityLabel={copy.dismissLabel}
              disabled={!interactive}
              className="min-h-12 min-w-12 items-center justify-center rounded-xl px-2"
              onPress={() => updateState(reduceGenUiCardState(activeSpec, cardState, { type: "dismiss" }))}
            >
              <AppText className="font-goat-medium text-xs text-foreground-muted">{copy.dismissLabel}</AppText>
            </Pressable>
          ) : null}
        </View>
      ) : null}
      <GenUiNodeView
        node={activeSpec.root}
        evaluated={evaluated}
        interactive={interactive}
        copy={copy}
        onStateChange={handleStateChange}
        onTriggerIntent={handleTriggerIntent}
        onCopyInline={handleCopyInline}
        canTriggerIntent={canTriggerIntent}
      />
      {feedback ? (
        <AppText testID="genui-card-feedback" accessibilityLiveRegion="polite" className="text-xs text-foreground-muted">
          {feedback}
        </AppText>
      ) : null}
    </View>
  );
}
