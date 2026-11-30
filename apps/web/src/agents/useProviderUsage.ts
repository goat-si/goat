import { useEffect, useState } from "react";
import { useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import type { Selection } from "../providers/ModelChip.tsx";
import { selectUsage } from "./usageSelection.ts";

export function useProviderUsage(selection: Selection) {
  const entries = useProviderEntries();
  const feed = useProviderFeed();
  const [, tick] = useState(0);
  const entry = entries?.find((item) => item.instanceId === selection.instanceId);
  const source = entry?.usage?.providerInstanceId === selection.instanceId ? entry.usage : undefined;
  const result = selectUsage(source, selection.model);
  useEffect(() => {
    const refresh = () => tick((value) => value + 1);
    const delay = result.resetsAt ? Date.parse(result.resetsAt) - Date.now() : 0;
    const timer = delay > 0 ? window.setTimeout(refresh, Math.min(delay + 1, 2147483647)) : undefined;
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => { if (timer !== undefined) window.clearTimeout(timer); window.removeEventListener("focus", refresh); document.removeEventListener("visibilitychange", refresh); };
  }, [result.resetsAt, source, selection.instanceId, selection.model, feed?.status]);
  if (feed?.status === "refused") return { ...result, state: "unavailable" as const };
  return { ...result, stale: result.stale || feed?.status !== "live" };
}
