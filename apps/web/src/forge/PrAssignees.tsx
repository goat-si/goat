import "../i18n/groups/providers.ts";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useWebT, webT } from "../i18n/index.ts";
import { newId } from "../host/client.ts";
import { CheckIcon, UserPlusIcon, UsersIcon } from "../components/solar";
import { PullRequestCandidatePicker } from "../components/pullRequest/PullRequestCandidatePicker";
import { Button } from "../components/ui/button";
import type { ForgePort } from "./forgePort.ts";
import type { AssigneeCandidate, AssigneeCandidates, PrActionScope } from "./forgePrActionsPort.ts";
import type { PullRequestActor } from "@goat2/contracts-rs";
import { raise } from "../lib/raise.ts";
import { localizeForgeError } from "./localizeForgeError.ts";

type Snapshot = { list: AssigneeCandidates | null; search: AssigneeCandidates | null; query: string; loading: boolean; pending: boolean; uncertain: boolean; unavailable: boolean; error: string | null };
type Entry = { snapshot: Snapshot; listeners: Set<() => void>; read: number; searchRead: number };
const stores = new WeakMap<ForgePort, Map<string, Entry>>();
function entryFor(port: ForgePort, key: string): Entry {
  let entries = stores.get(port);
  if (!entries) { entries = new Map(); stores.set(port, entries); }
  let entry = entries.get(key);
  if (!entry) {
    if (entries.size >= 128) for (const [oldKey, old] of entries) {
      if (!old.listeners.size && !old.snapshot.pending && !old.snapshot.loading && !old.snapshot.uncertain && !old.snapshot.error) { entries.delete(oldKey); break; }
    }
    entry = { snapshot: { list: null, search: null, query: "", loading: false, pending: false, uncertain: false, unavailable: false, error: null }, listeners: new Set(), read: 0, searchRead: 0 };
    entries.set(key, entry);
  }
  return entry;
}
// Token and read counters change in module functions: React Compiler cannot compile a component that mutates the
// entry it read during render.
function nextReadToken(entry: Entry, kind: "read" | "searchRead"): number { return ++entry[kind]; }
function invalidateReads(entry: Entry) { entry.read++; entry.searchRead++; }
function update(entry: Entry, next: Partial<Snapshot>) {
  entry.snapshot = { ...entry.snapshot, ...next };
  for (const listener of entry.listeners) listener();
}
function allowedPermissions(value: Awaited<ReturnType<NonNullable<ForgePort["getPrCapabilities"]>>>) {
  return value.capabilities.assignees === true && value.viewerPermissions.assignees === true;
}
function message(error: unknown): string { return error instanceof Error ? localizeForgeError(error.message) : webT("pullRequestPanel.operationFailed"); }
function CandidateActor({ person }: { person: AssigneeCandidate }) {
  const [failed, setFailed] = useState<string | null>(null);
  return <span className="flex min-w-0 flex-1 items-center gap-1.5">{person.avatarUrl && person.avatarUrl !== failed ? <img aria-hidden alt="" src={person.avatarUrl} loading="lazy" className="size-4 shrink-0 rounded-full bg-muted object-cover" onError={() => setFailed(person.avatarUrl)} /> : <span aria-hidden className="flex size-4 shrink-0 items-center justify-center rounded-full bg-muted text-[length:max(12px,0.75rem)] leading-none font-medium text-muted-foreground">{[...person.login][0]?.toUpperCase()}</span>}<span className="truncate">{person.name ? `${person.name} (@${person.login})` : person.login}</span></span>;
}

export function PrAssignees({ port, scope, scopeKey, version, allowed, blocked, assignees }: { port: ForgePort; scope: PrActionScope; scopeKey: string; version: number; allowed: boolean; blocked: boolean; assignees?: ReadonlyArray<PullRequestActor> | undefined }) {
  const t = useWebT();
  // Cached on (port, scopeKey): the cache only evicts entries with no listener, and a mounted reader keeps its
  // subscription below, so the entry it holds stays the one in the cache; its state is read through that subscription.
  const entry = entryFor(port, scopeKey);
  const state = useSyncExternalStore((listener) => { entry.listeners.add(listener); return () => { entry.listeners.delete(listener); }; }, () => entry.snapshot, () => entry.snapshot);
  const [open, setOpen] = useState(false), [query, setQuery] = useState(""), [debounced, setDebounced] = useState("");
  const permitted = allowed && !state.unavailable;
  const read = async (search = "") => {
    if (!port.getPrAssigneeCandidates) return;
    const kind = search ? "searchRead" : "read", token = nextReadToken(entry, kind);
    update(entry, search ? { query: search, search: null, loading: true, error: null } : { loading: true, error: null });
    try {
      const result = await port.getPrAssigneeCandidates({ ...scope, input: search ? { query: search } : {} });
      if (entry[kind] !== token) return;
      update(entry, search ? { search: result, loading: false } : { list: result, loading: false });
    } catch (error: unknown) {
      if (entry[kind] !== token) return;
      update(entry, { loading: false, error: message(error), unavailable: entry.snapshot.unavailable || (error as { reason?: string })?.reason === "owner_unavailable" });
    }
  };
  // ratchet-allow react-effect-hooks -- load assigned people for this PR after its permissions are known.
  useEffect(() => { if (permitted && !entry.snapshot.uncertain) void read(); }, [permitted, scopeKey, version]);
  // ratchet-allow react-effect-hooks -- debounce host-side candidate searches.
  useEffect(() => { const timer = window.setTimeout(() => setDebounced(query.trim()), 250); return () => window.clearTimeout(timer); }, [query]);
  // ratchet-allow react-effect-hooks -- search the host only when its initial page is truncated.
  useEffect(() => { if (open && permitted && state.list?.truncated && debounced) void read(debounced); }, [open, permitted, scopeKey, version, state.list?.truncated, debounced]);
  const change = async (candidate: AssigneeCandidate) => {
    if (entry.snapshot.pending || entry.snapshot.uncertain || blocked || !port.getPrCapabilities || !port.setPrAssignees) return;
    update(entry, { pending: true, error: null });
    let sent = false;
    try {
      const permissions = await port.getPrCapabilities(scope);
      if (!allowedPermissions(permissions) || !port.supportsPrMethod?.("pull_request_set_assignees")) raise(new Error(t("pullRequestPanel.assigneesUnavailable")));
      await port.setPrAssignees({ ...scope, input: { assignees: [candidate.id], assigned: !candidate.isAssigned } }, newId());
      sent = true;
      const fresh = await port.getPrCapabilities(scope);
      if (!allowedPermissions(fresh) || !port.supportsPrMethod?.("pull_request_assignee_candidates") || !port.getPrAssigneeCandidates) raise(new Error(t("pullRequestPanel.assigneesUnavailable")));
      const list = await port.getPrAssigneeCandidates({ ...scope, input: {} });
      invalidateReads(entry);
      update(entry, { list, search: null, pending: false });
      if (debounced && list.truncated) void read(debounced);
    } catch (error: unknown) {
      const failure = error as { code?: string; reason?: string };
      const uncertain = failure?.code === "unknown_outcome" || failure?.reason === "unknown_outcome";
      update(entry, { pending: false, uncertain, unavailable: entry.snapshot.unavailable || failure?.reason === "owner_unavailable", error: uncertain ? t("pullRequestPanel.assigneeUncertain") : sent ? `${t("pullRequestPanel.assigneeRefreshFailed")} ${message(error)}` : message(error) });
    }
  };
  const acknowledge = async () => {
    if (!port.getPrCapabilities || !port.getPrAssigneeCandidates || entry.snapshot.pending) return;
    update(entry, { pending: true });
    try {
      const permissions = await port.getPrCapabilities(scope);
      if (!allowedPermissions(permissions) || !port.supportsPrMethod?.("pull_request_assignee_candidates")) raise(new Error(t("pullRequestPanel.assigneesUnavailable")));
      const list = await port.getPrAssigneeCandidates({ ...scope, input: {} });
      invalidateReads(entry);
      update(entry, { list, search: null, uncertain: false, pending: false, error: null });
    } catch (error: unknown) { update(entry, { pending: false, error: message(error) }); }
  };
  const retry = async () => {
    if (!port.getPrCapabilities) return;
    try {
      const permissions = await port.getPrCapabilities(scope);
      if (!allowedPermissions(permissions) || !port.supportsPrMethod?.("pull_request_assignee_candidates")) raise(new Error(t("pullRequestPanel.assigneesUnavailable")));
      await read();
    } catch (error: unknown) { update(entry, { error: message(error) }); }
  };
  const normalized = query.trim().toLowerCase();
  const shown = state.list?.truncated && debounced && state.query === debounced ? state.search : state.list;
  const candidates = (shown?.candidates ?? []).filter((person) => !normalized || `${person.login} ${person.name ?? ""}`.toLowerCase().includes(normalized));
  const assigned = (!permitted || state.error) && assignees ? assignees : state.list ? state.list.candidates.filter((person) => person.isAssigned) : assignees;
  return <div data-pr-detail-assignees="" className="grid min-h-7 min-w-0 grid-cols-[6rem_minmax(0,1fr)] items-center gap-2 text-xs sm:min-h-6">
    <span className="flex items-center gap-1.5 text-muted-foreground"><UsersIcon className="size-3.5" />{t("pullRequestPanel.assignees")}</span>
    <span className="flex min-w-0 flex-wrap items-center gap-1">
      {assigned ? assigned.map((person) => <span key={person.login} className="text-foreground">{person.name || person.login}</span>) : <span className="text-muted-foreground">{t("providers.state.unavailable")}</span>}
      {assigned && assigned.length === 0 ? <span className="text-muted-foreground">{state.list?.truncated ? t("pullRequestPanel.assigneesPartial") : t("providers.details.none")}</span> : null}
      <PullRequestCandidatePicker icon={<UserPlusIcon className="size-3.5" />} label={t("pullRequestPanel.changeAssignees")} allowed={permitted} disabledReason={t("pullRequestPanel.assigneesUnavailable")} open={open} onOpenChange={setOpen} query={query} onQueryChange={setQuery} searchLabel={t("pullRequestPanel.searchAssignees")} isPending={state.loading && !shown} error={state.list === null ? state.error : null} candidates={candidates} emptyLabel={t("pullRequestPanel.noAssignees")} noMatchLabel={t("pullRequestPanel.noAssigneeMatch")} errorLabel={t("pullRequestPanel.assigneeReadError")} truncated={shown?.truncated === true} truncatedLabel={t("pullRequestPanel.assigneesTruncated")} candidateKey={(person) => person.id} disabled={state.pending || state.uncertain || blocked || !!state.error} onSelect={(person) => void change(person)}>{(person) => <><CandidateActor person={person} />{person.isAssigned ? <CheckIcon aria-label={t("pullRequestPanel.assigned")} className="size-3.5 shrink-0" /> : null}</>}</PullRequestCandidatePicker>
      {state.error ? <span role="alert" className="text-destructive">{state.error} {state.uncertain ? <Button size="xs" variant="outline" disabled={state.pending} onClick={() => void acknowledge()}>{t("pullRequestPanel.checkedPr")}</Button> : <Button size="xs" variant="outline" disabled={!permitted || state.pending} onClick={() => void retry()}>{t("pullRequestPanel.retryAssignees")}</Button>}</span> : null}
    </span>
  </div>;
}
