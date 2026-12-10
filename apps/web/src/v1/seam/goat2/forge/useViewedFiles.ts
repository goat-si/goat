import { useEffect, useRef, useState } from "react";
import { newId } from "../../../../host/client.ts";
import { useWebT } from "../../../../i18n/index";
import { toastManager } from "../../../components/ui/toast";
import { useRenderPhase } from "../../../../lib/renderPhase.ts";
import type { ForgePort } from "./forgePort.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";

type Viewed = Awaited<ReturnType<NonNullable<ForgePort["getPullRequestViewedFiles"]>>>;
type Entry = { value: Viewed | null; error: boolean; pending: boolean; uncertain: boolean; epoch: number };

// The entry is mutated in place and the hook re-renders through notify(). React Compiler cannot compile a hook that
// mutates a value it read during render, so the read and the write run in these module functions, unchanged.
function startViewedFilesRead(current: Entry, port: ForgePort, scope: PrActionScope, enabled: boolean, refreshTick: number, notify: () => void): (() => void) | undefined {
  let cancelled = false;
  if (!enabled || !port.getPullRequestViewedFiles) return;
  const readEpoch = current.epoch;
  void port.getPullRequestViewedFiles({ ...scope, ...(current.uncertain || refreshTick ? { refresh: true } : {}) }).then((value) => {
    if (cancelled || current.epoch !== readEpoch || current.pending) return;
    current.value = value; current.error = false; current.uncertain = false; notify();
  }).catch(() => {
    if (cancelled || current.epoch !== readEpoch || current.pending) return;
    current.error = true; notify();
  });
  return () => { cancelled = true; };
}

async function toggleViewedFile(
  current: Entry,
  path: string,
  checked: boolean,
  { port, scope, enabled, t, notify }: { port: ForgePort; scope: PrActionScope; enabled: boolean; t: ReturnType<typeof useWebT>; notify: () => void },
): Promise<void> {
  if (!enabled || !port.setPrFileViewed || current.pending || current.uncertain || !current.value) return;
  const previous = current.value.files.find((file) => file.path === path);
  if (!previous) return;
  current.pending = true;
  current.value = { ...current.value, files: current.value.files.map((file) => file.path === path ? { ...file, state: checked ? "viewed" : "unviewed" } : file) };
  notify();
  try { await port.setPrFileViewed({ ...scope, input: { path, viewed: checked } }, newId()); }
  catch (error: unknown) {
    if (current.value) current.value = { ...current.value, files: current.value.files.map((file) => file.path === path ? previous : file) };
    const detail = error as { code?: string; reason?: string } | null;
    current.uncertain = detail?.code === "unknown_outcome" || detail?.reason === "unknown_outcome";
    toastManager.add({ type: "error", title: t(current.uncertain ? "pullRequestPanel.actionUncertain" : "pullRequestPanel.actionFailed") });
  } finally {
    current.pending = false;
    // Any earlier read may have observed the state before this write settled.
    current.epoch++;
    notify();
  }
}

/** Lives with the detail surface, so leaving the Code tab cannot reset an admitted write. */
export function useViewedFiles(port: ForgePort, scope: PrActionScope, scopeKey: string, accountId: string | undefined, enabled: boolean, version: number, refreshTick: number) {
  const t = useWebT();
  const entries = useRef(new Map<string, Entry>());
  const [, render] = useState(0);
  const key = JSON.stringify([scopeKey, accountId ?? null]);
  // The entry cache lives in a ref and its fields change in place: read both on every render.
  const current = useRenderPhase(() => {
    let entry = entries.current.get(key);
    if (!entry) { entry = { value: null, error: false, pending: false, uncertain: false, epoch: 0 }; entries.current.set(key, entry); }
    return entry;
  });
  // Plain field reads: React Compiler caches allocations and calls, never a destructure, so these run every render.
  const { value, error, pending, uncertain, epoch } = current;
  const notify = () => render((tick) => tick + 1);
  // ratchet-allow react-effect-hooks -- a fresh scoped read resolves unknown outcomes only when it starts after the write settles.
  useEffect(() => startViewedFilesRead(current, port, scope, enabled, refreshTick, notify), [port, key, enabled, version, refreshTick, epoch]);
  const toggle = (path: string, checked: boolean) => toggleViewedFile(current, path, checked, { port, scope, enabled, t, notify });
  return { viewed: enabled ? value : null, viewedError: enabled && error, viewedPending: pending || uncertain, toggle };
}
