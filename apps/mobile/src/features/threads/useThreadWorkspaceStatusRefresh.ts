import type { ScopedThreadRef } from "@goat2/contracts";
import { useCallback, useEffect, useEffectEvent, useRef } from "react";
import { AppState } from "react-native";

import { useFocusedForegroundInterval } from "../../lib/useForegroundInterval";
import { useQuietThreadShell } from "../../state/entities";

const ATTENTION_REFRESH_MS = 30_000;

/**
 * Keeps a thread's workspace status current, by the rules of web's useThreadWorkspaceStatus: on
 * each run; and while the worktree needs attention, on returning to the app, every half minute,
 * and on new thread items (a terminal that restored the folder starts no run but leaves a notice).
 * The half-minute timer stops while the app is backgrounded or the thread screen is not focused.
 */
export function useThreadWorkspaceStatusRefresh(
  threadRef: ScopedThreadRef,
  needsAttention: boolean,
  refresh: () => void,
) {
  const shell = useQuietThreadShell(threadRef);
  const latestRunId = shell?.latestRun?.runId ?? null;
  const itemCount = needsAttention ? (shell?.itemCount ?? null) : null;
  const onRefresh = useEffectEvent(refresh);
  const seenRunId = useRef(latestRunId);
  const seenItemCount = useRef(itemCount);

  // oxlint-disable-next-line goat/react-effect-budget -- a new run on the server re-reads its status
  useEffect(() => {
    if (seenRunId.current === latestRunId) return;
    seenRunId.current = latestRunId;
    onRefresh();
  }, [latestRunId]);

  // oxlint-disable-next-line goat/react-effect-budget -- new thread items re-read a status that needs attention
  useEffect(() => {
    const seen = seenItemCount.current;
    seenItemCount.current = itemCount;
    if (seen === null || itemCount === null || seen === itemCount) return;
    onRefresh();
  }, [itemCount]);

  // oxlint-disable-next-line goat/react-effect-budget -- rereads on returning to the app while attention is needed
  useEffect(() => {
    if (!needsAttention) return;
    let appState = AppState.currentState;
    const subscription = AppState.addEventListener("change", (next) => {
      const returned = appState !== "active" && next === "active";
      appState = next;
      if (returned) onRefresh();
    });
    return () => subscription.remove();
  }, [needsAttention]);

  const refreshWhileActive = useCallback(() => {
    if (AppState.currentState === "active") refresh();
  }, [refresh]);
  useFocusedForegroundInterval(refreshWhileActive, ATTENTION_REFRESH_MS, needsAttention);
}
