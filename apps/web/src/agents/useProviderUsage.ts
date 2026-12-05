import { useEffect, useRef, useState } from "react";
import { useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import type { Selection } from "../providers/ModelChip.tsx";
import { selectUsage } from "./usageSelection.ts";

/** Minimum interval between focus/visibilitychange refreshes so paired alt-tab events coalesce into one render. */
export const USAGE_FOCUS_COALESCE_MS = 100;

export function useProviderUsage(selection: Selection | null) {
  const entries = useProviderEntries();
  const feed = useProviderFeed();
  const [, tick] = useState(0);
  const lastFocusRefreshAtRef = useRef(-Infinity);
  const entry = entries?.find((item) => item.instanceId === selection?.instanceId);
  const source = entry && entry.usage?.providerInstanceId === selection?.instanceId ? entry.usage : undefined;
  const result = selectUsage(source, selection?.model ?? "");
  useEffect(() => {
    const refresh = () => tick((value) => value + 1);
    const onFocusOrVisible = () => {
      const now = Date.now();
      if (now - lastFocusRefreshAtRef.current < USAGE_FOCUS_COALESCE_MS) return;
      lastFocusRefreshAtRef.current = now;
      refresh();
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") return;
      onFocusOrVisible();
    };
    const delay = result.resetsAt ? Date.parse(result.resetsAt) - Date.now() : 0;
    const timer = delay > 0 ? window.setTimeout(refresh, Math.min(delay + 1, 2147483647)) : undefined;
    window.addEventListener("focus", onFocusOrVisible);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      if (timer !== undefined) window.clearTimeout(timer);
      window.removeEventListener("focus", onFocusOrVisible);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [result.resetsAt, source, selection?.instanceId, selection?.model, feed?.status]);
  if (feed?.status === "refused") return { ...result, state: "unavailable" as const };
  return { ...result, stale: result.stale || feed?.status !== "live" };
}
