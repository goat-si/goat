import "../i18n/groups/providers.ts";
import { useLatestRef } from "../lib/useLatest";
import { raise } from "../lib/raise.ts";
import { useEffect, useState, useSyncExternalStore } from "react";
import { newId } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { CalendarIcon, CheckIcon } from "../components/solar";
import { PullRequestCandidatePicker } from "../components/pullRequest/PullRequestCandidatePicker";
import { Button } from "../components/ui/button";
import type { ForgePort } from "./forgePort.ts";
import type { Milestone, MilestoneCandidates, PrActionScope } from "./forgePrActionsPort.ts";
import { localizeForgeError } from "./localizeForgeError.ts";

type State = { list: MilestoneCandidates | null; current: Milestone | null | undefined; loading: boolean; pending: boolean; uncertain: boolean; error: string | null };
type Entry = { state: State; listeners: Set<() => void>; read: number; detailAtOverride?: object };
const stores = new WeakMap<ForgePort, Map<string, Entry>>();
function getEntry(port: ForgePort, key: string): Entry {
  let entries = stores.get(port);
  if (!entries) { entries = new Map(); stores.set(port, entries); }
  let entry = entries.get(key);
  if (!entry) {
    if (entries.size >= 128) for (const [oldKey, old] of entries) {
      if (!old.listeners.size && !old.state.pending && !old.state.loading && !old.state.uncertain && !old.state.error) { entries.delete(oldKey); break; }
    }
    entry = { state: { list: null, current: undefined, loading: false, pending: false, uncertain: false, error: null }, listeners: new Set(), read: 0 };
    entries.set(key, entry);
  }
  return entry;
}
// The entry's read token and detail marker change in module functions: React Compiler cannot compile a component
// that mutates the entry it read during render.
function nextRead(entry: Entry): number { return ++entry.read; }
function bumpRead(entry: Entry) { entry.read++; }
function markDetail(entry: Entry, detail: object) { entry.detailAtOverride = detail; }
function clearDetailOverride(entry: Entry) { delete entry.detailAtOverride; }
function update(entry: Entry, patch: Partial<State>) {
  entry.state = { ...entry.state, ...patch };
  for (const listener of entry.listeners) listener();
}
function permitted(value: Awaited<ReturnType<NonNullable<ForgePort["getPrCapabilities"]>>>) {
  return (value.capabilities as typeof value.capabilities & { milestone?: boolean }).milestone === true && (value.viewerPermissions as typeof value.viewerPermissions & { milestone?: boolean }).milestone === true;
}

export function PrMilestone({ port, scope, scopeKey, allowed, blocked, current, detail }: { port: ForgePort; scope: PrActionScope; scopeKey: string; allowed: boolean; blocked: boolean; current: Milestone | null | undefined; detail: object }) {
  const t = useWebT();
  // Cached on (port, scopeKey): the cache only evicts entries with no listener, and a mounted reader keeps its
  // subscription below, so the entry it holds stays the one in the cache; its state is read through that subscription.
  const entry = getEntry(port, scopeKey);
  const state = useSyncExternalStore((listener) => { entry.listeners.add(listener); return () => { entry.listeners.delete(listener); }; }, () => entry.state, () => entry.state);
  const latestDetail = useLatestRef(detail);
  const [open, setOpen] = useState(false), [query, setQuery] = useState(""), [debounced, setDebounced] = useState("");
  // ratchet-allow react-effect-hooks -- debounce searches before requesting bounded remote pages.
  useEffect(() => { const timer = window.setTimeout(() => setDebounced(query.trim()), 250); return () => window.clearTimeout(timer); }, [query]);
  const errorText = (error: unknown) => error instanceof Error ? localizeForgeError(error.message) : t("pullRequestPanel.operationFailed");
  const read = async (search = debounced) => {
    if (!port.getPrMilestoneCandidates) return;
    const token = nextRead(entry);
    update(entry, { loading: true, error: null });
    try {
      const list = await port.getPrMilestoneCandidates({ ...scope, input: search ? { query: search } : {} });
      if (token === entry.read) {
        const knownCurrent = list.candidates.find((item) => item.isCurrent);
        if (knownCurrent) markDetail(entry, latestDetail.current);
        update(entry, { list, loading: false, ...(knownCurrent ? { current: knownCurrent } : {}) });
      }
    } catch (error: unknown) {
      if (token === entry.read) update(entry, { loading: false, error: errorText(error) });
    }
  };
  // Declared after read (React Compiler refuses a use before the declaration); they still run in this order, after
  // the debounce effect.
  // ratchet-allow react-effect-hooks -- fetch candidates for the current query when the picker is open.
  useEffect(() => { if (open && allowed && !entry.state.uncertain && !entry.state.pending) void read(debounced); }, [open, allowed, scopeKey, debounced]);
  // ratchet-allow react-effect-hooks -- replace a write's temporary display once a newer detail arrives, but never while its outcome is unsettled.
  useEffect(() => {
    if (entry.state.current !== undefined && !entry.state.pending && !entry.state.uncertain && entry.detailAtOverride !== detail) {
      clearDetailOverride(entry);
      bumpRead(entry);
      update(entry, { current: undefined, list: null, loading: false });
      if (open && allowed) void read();
    }
  }, [detail, entry, state.pending, state.uncertain]);
  const verify = async () => {
    if (!port.getPrCapabilities || !permitted(await port.getPrCapabilities(scope))) throw new Error(t("pullRequestPanel.milestoneUnavailable"));
  };
  const change = async (candidate: Milestone | null) => {
    if (entry.state.pending || entry.state.uncertain || blocked || !port.setPrMilestone) return;
    bumpRead(entry);
    update(entry, { pending: true, loading: false, error: null });
    let sent = false;
    try {
      await verify();
      if (!port.supportsPrMethod?.("pull_request_set_milestone")) raise(new Error(t("pullRequestPanel.milestoneUnavailable")));
      await port.setPrMilestone({ ...scope, input: { milestone: candidate?.number ?? null } }, newId());
      sent = true;
      bumpRead(entry);
      markDetail(entry, latestDetail.current);
      update(entry, { current: candidate, list: null, loading: false });
      await verify();
      if (!port.getPrMilestoneCandidates || !port.supportsPrMethod?.("pull_request_milestone_candidates")) raise(new Error(t("pullRequestPanel.milestoneUnavailable")));
      const list = await port.getPrMilestoneCandidates({ ...scope, input: debounced ? { query: debounced } : {} });
      update(entry, { list, pending: false });
    } catch (error: unknown) {
      const failure = error as { code?: string; reason?: string };
      const uncertain = failure?.code === "unknown_outcome" || failure?.reason === "unknown_outcome";
      update(entry, { pending: false, uncertain, error: uncertain ? t("pullRequestPanel.milestoneUncertain") : sent ? `${t("pullRequestPanel.milestoneRefreshFailed")} ${errorText(error)}` : errorText(error) });
    }
  };
  const acknowledge = async () => {
    if (entry.state.pending) return;
    update(entry, { pending: true });
    try {
      await verify();
      const result = await port.getPullRequest({ ...scope, includeDetail: true, refresh: true });
      const detail = result.detail as (typeof result.detail & { milestone?: { current: Milestone | null } });
      if (!detail?.milestone) raise(new Error(t("pullRequestPanel.milestoneReadError")));
      bumpRead(entry);
      markDetail(entry, latestDetail.current);
      update(entry, { current: detail.milestone.current, list: null, uncertain: false, pending: false, error: null });
    } catch (error: unknown) { update(entry, { pending: false, error: `${t("pullRequestPanel.milestoneUncertain")} ${errorText(error)}` }); }
  };
  const visible = state.current === undefined ? current : state.current;
  const normalized = query.trim().toLowerCase();
  const choices: Array<Milestone | null> = [null, ...(state.list?.candidates ?? []).filter((item) => `${item.title} ${item.description ?? ""}`.toLowerCase().includes(normalized))];
  const shown = normalized ? choices.filter((item) => item !== null || t("pullRequestPanel.clearMilestone").toLowerCase().includes(normalized)) : choices;
  return <div data-pr-detail-milestone="" className="grid min-h-7 min-w-0 grid-cols-[6rem_minmax(0,1fr)] items-center gap-2 text-xs sm:min-h-6">
    <span className="flex items-center gap-1.5 text-muted-foreground"><CalendarIcon className="size-3.5" />{t("pullRequestPanel.milestone")}</span>
    <span className="flex min-w-0 flex-wrap items-center gap-1">
      <span className={visible ? "text-foreground" : "text-muted-foreground"}>{visible?.title ?? (visible === null ? t("providers.details.none") : t("providers.state.unavailable"))}</span>
      <PullRequestCandidatePicker icon={<CalendarIcon className="size-3.5" />} label={t("pullRequestPanel.changeMilestone")} allowed={allowed} disabledReason={t("pullRequestPanel.milestoneUnavailable")} open={open} onOpenChange={setOpen} query={query} onQueryChange={(value) => setQuery(value.slice(0, 100))} searchLabel={t("pullRequestPanel.searchMilestones")} isPending={state.loading && !state.list} error={!state.list ? state.error : null} candidates={shown} emptyLabel={t("pullRequestPanel.noMilestones")} noMatchLabel={t("pullRequestPanel.noMilestoneMatch")} errorLabel={t("pullRequestPanel.milestoneReadError")} truncated={state.list?.truncated === true} truncatedLabel={t(debounced ? "pullRequestPanel.milestoneSearchLimited" : "pullRequestPanel.milestonesTruncated")} candidateKey={(item) => item ? String(item.number) : "clear"} disabled={state.loading || state.pending || state.uncertain || blocked || !!state.error} onSelect={(item) => void change(item)}>{(item) => <><span className="min-w-0 flex-1 truncate">{item ? item.title : t("pullRequestPanel.clearMilestone")}</span>{item && (visible?.number === item.number || (visible === undefined && "isCurrent" in item && item.isCurrent)) ? <CheckIcon aria-label={t("pullRequestPanel.currentMilestone")} className="size-3.5 shrink-0" /> : null}</>}</PullRequestCandidatePicker>
      {state.error ? <span role="alert" className="text-destructive">{state.error} {state.uncertain ? <Button size="xs" variant="outline" disabled={state.pending} onClick={() => void acknowledge()}>{t("pullRequestPanel.checkedPr")}</Button> : <Button size="xs" variant="outline" disabled={!allowed || state.pending} onClick={() => void read()}>{t("pullRequestPanel.retryMilestones")}</Button>}</span> : null}
    </span>
  </div>;
}
