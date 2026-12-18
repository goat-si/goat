import { scopeThreadRef } from "@goat2/client-runtime/environment";
import {
  GOAT_BOT_READING_LIMIT_MS,
  advanceGoatBotFace,
  createFaceMotionArbiter,
  faceMotionEligible,
  faceMotionStatePriority,
  goatBotFaceKey,
  goatBotFaceMotion,
  goatBotFaceTasks,
  goatBotItemReaders,
  goatBotReplyingSince,
  goatBotRowFaceSignals,
  goatBotRowReadingUntil,
  type FaceMotion,
  type GoatBotFaceInput,
  type GoatBotFaceState,
  type GoatBotRowStatus,
} from "@goat2/client-runtime/goatBot";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useIsFocused } from "@react-navigation/native";
import * as DateTime from "effect/DateTime";
import { useEffect, useState } from "react";

import { useReduceMotionEnabled } from "../../lib/appState";
import { usePaneVisible } from "../../lib/paneVisibility";
import { useSyncExternalStoreWhileVisible } from "../../lib/useSyncExternalStoreWhileVisible";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { useDeadlinePassed, useNowAfter } from "../../lib/clock";
import { filterMobileBotTurnItems } from "../../lib/mobileInternalTurnNotice";
import { useThreadShell } from "../../state/entities";
import { useThreadVisibleTurnItems } from "../../state/use-thread-detail";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";

/**
 * A bot's face, from its conversation shell and the task chips in its conversation, which the
 * roster and chat already hold: the main bot's unless a member's conversation is given. Mobile has
 * no waiting badge, so every waiting chip counts.
 */
export function useMobileGoatBotFace(
  activity: GoatBotFaceInput["activity"],
  conversation?: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | null,
  /**
   * For a roster row: its bot status (null until it loads) and the shell alone, without the
   * conversation's detail. The status says what waits, whether the bot is reading, and its work.
   */
  row?: { readonly status: GoatBotRowStatus | null },
  /** A bot this phone may no longer read: idle at once, without the face hold. */
  rest?: boolean,
): {
  readonly state: GoatBotFaceState;
  readonly since: number | null;
} {
  const home = useMobileGoatBotHomeMode();
  const botRef = conversation === undefined ? home.botRef : conversation;
  const shell = useThreadShell(
    botRef ? scopeThreadRef(botRef.environmentId, botRef.threadId) : null,
  );
  const items = useThreadVisibleTurnItems({
    environmentId: row === undefined ? (botRef?.environmentId ?? null) : null,
    threadId: row === undefined ? (botRef?.threadId ?? null) : null,
  });
  // The bot's own reply turns carry no chip, so reading comes from the unanswered message.
  const replyingSince = goatBotReplyingSince({
    visibleTurnItems: filterMobileBotTurnItems(items),
    readers: goatBotItemReaders,
  });
  const readingUntil =
    replyingSince === null ? Number.NaN : Date.parse(replyingSince) + GOAT_BOT_READING_LIMIT_MS;
  const readingOver = useDeadlinePassed(Number.isFinite(readingUntil) ? readingUntil : null);
  const reading = Number.isFinite(readingUntil) && !readingOver;
  // One timeout: the clock is read again when the row's reading window closes.
  const rowStatus = row?.status ?? null;
  const now = useNowAfter(rowStatus === null ? null : goatBotRowReadingUntil(rowStatus));
  const signals = rowStatus === null ? null : goatBotRowFaceSignals(rowStatus, now);
  // A loaded status without tasks (an older server) leaves the work to the shell, as before.
  const tasks = signals === null ? goatBotFaceTasks(items) : signals.tasks;
  const input: GoatBotFaceInput = {
    activity: activity ?? (reading ? READING : (signals?.activity ?? null)),
    waitingCount: rowStatus?.waitingCount ?? 0,
    shell: shell?.source ?? null,
    tasks,
  };
  const key = goatBotFaceKey(input);
  // The clock is read inside the updaters so a restarted render gets the current time.
  const [track, setTrack] = useState(() => firstFaceTrack(input));
  const due = useDeadlinePassed(track.wakeAt);
  if (track.key !== key || due) {
    setTrack((previous) => advanceGoatBotFace(previous, input, Date.now()));
  }
  if (rest === true) return { state: "idle", since: null };
  const state = track.hold.shown;
  const runStartedAt = (shell?.source ?? null)?.activityRunStartedAt;
  // Which work started last decides which of several working faces moves.
  const readingSince =
    replyingSince ?? (signals?.activity ? (rowStatus?.latest?.at ?? null) : null);
  const since =
    state === "reading" && readingSince !== null
      ? Date.parse(readingSince)
      : (tasks?.activeSince ??
        (runStartedAt === null || runStartedAt === undefined
          ? null
          : DateTime.toEpochMillis(runStartedAt)));
  return { state, since: since !== null && Number.isFinite(since) ? since : null };
}

const READING = { state: "reading" } as const;

function firstFaceTrack(input: GoatBotFaceInput) {
  return advanceGoatBotFace(null, input, Date.now());
}

// Screens that are mounted but not focused never claim, so one arbiter serves the app.
const faceMotionArbiter = createFaceMotionArbiter();
let lastFaceLabel = 0;
const nextFaceLabel = () => ++lastFaceLabel;

/**
 * The eye motion this face runs now, or null. It moves only while reading or working, on screen,
 * on the focused screen, with the app active and Reduce Motion off, and only if it holds the one
 * motion (chat header first, then the most recently started work).
 */
export function useMobileGoatBotFaceMotion(
  state: GoatBotFaceState,
  rank: number,
  since: number | null,
  onScreen: boolean,
  seed?: string | null,
): FaceMotion | null {
  const active = useResumeSafeAnimationActive();
  const reducedMotion = useReduceMotionEnabled();
  const focused = useIsFocused();
  // Each iOS workspace tab renders the same routes, so a face in a hidden tab still reads focused.
  const paneVisible = usePaneVisible();
  const [label] = useState(nextFaceLabel);
  const eligible = faceMotionEligible({
    state,
    visible: onScreen && focused && paneVisible,
    active,
    reducedMotion,
  });
  const effectiveRank = faceMotionStatePriority(state) * 10 + rank;
  // oxlint-disable-next-line goat/react-effect-budget -- holds this face's claim in the app's one-motion arbiter while it may move
  useEffect(() => {
    if (!eligible) return;
    faceMotionArbiter.claim(label, effectiveRank, since);
    return () => faceMotionArbiter.release(label);
  }, [eligible, label, effectiveRank, since]);
  // A face in a hidden tab cannot move, so it does not follow which face holds the motion either.
  const owner = useSyncExternalStoreWhileVisible(faceMotionArbiter.subscribe, faceMotionArbiter.owner);
  return eligible && owner === label ? goatBotFaceMotion(state, seed) : null;
}
