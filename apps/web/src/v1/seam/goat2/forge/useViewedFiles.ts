import { useEffect, useRef, useState } from "react";
import { newId } from "../../../../host/client.ts";
import { useWebT } from "../../../../i18n/index";
import { toastManager } from "../../../components/ui/toast";
import type { ForgePort } from "./forgePort.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";

type Viewed = Awaited<ReturnType<NonNullable<ForgePort["getPullRequestViewedFiles"]>>>;
type Entry = { value: Viewed | null; error: boolean; pending: boolean; uncertain: boolean; epoch: number };

/** Lives with the detail surface, so leaving the Code tab cannot reset an admitted write. */
export function useViewedFiles(port: ForgePort, scope: PrActionScope, scopeKey: string, accountId: string | undefined, enabled: boolean, version: number, refreshTick: number) {
  const t = useWebT();
  const entries = useRef(new Map<string, Entry>());
  const [, render] = useState(0);
  const key = JSON.stringify([scopeKey, accountId ?? null]);
  let entry = entries.current.get(key);
  if (!entry) { entry = { value: null, error: false, pending: false, uncertain: false, epoch: 0 }; entries.current.set(key, entry); }
  const current = entry;
  const notify = () => render((value) => value + 1);
  const epoch = current.epoch;
  // ratchet-allow react-effect-hooks -- a fresh scoped read resolves unknown outcomes only when it starts after the write settles.
  useEffect(() => {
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
  }, [port, key, enabled, version, refreshTick, epoch]);
  const toggle = async (path: string, checked: boolean) => {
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
  };
  return { viewed: enabled ? current.value : null, viewedError: enabled && current.error, viewedPending: current.pending || current.uncertain, toggle };
}
