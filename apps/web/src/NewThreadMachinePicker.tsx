import { localizeHostError } from "./i18n/hostErrors";
// GOAT 2 seam (lane goat2_ts_composer_machine_picker): the new thread's Run on control at the bottom of the composer. It is
// GOAT 1's composer machine picker (BranchToolbarEnvironmentSelector.tsx @ 916b5ccc1b2): a composer control with the
// machine's icon and name (:124-147), aria-label "Run on", the composer.host shortcut (Mod+Shift+H, packages/shared/src/
// keybindings.ts:269; ChatComposer openControl clicks it) and its tooltip "<machine> · <shortcut>" (:148-151), a "Run on"
// list of machines where one that cannot take the thread is disabled with its reason (:181-198), and no control at all when
// there is no other machine to pick (BranchToolbar.logic.ts shouldShowEnvironmentIndicator). The owner's 2026-12-05 brief
// adds the phone Fleet Switcher Sheet's search, status line and Recent picks (newThreadMachines.ts). Picking a machine
// loads that machine's projects, providers and Git projects over the host (get_machine_new_thread_options), as before.
import { Combobox as ComboboxPrimitive } from "~/lib/base-ui/combobox.ts";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { ComposerControl, ComposerControlChevron } from "./components/chat/ComposerControl";
import { ComposerContextLabel } from "./components/ComposerContextLabel";
import { EnvironmentMachineIcon } from "./components/EnvironmentMachineIcon";
import { useComposerMenuProps } from "./components/chat/composerEventScope";
import { CheckIcon, FolderIcon, FolderPlusIcon } from "./components/solar";
import { openCommandPalette } from "./commandPaletteBus";
import { clearMachineDispatchHighlight, useMachineDispatchHighlight } from "./fleet/dispatchToMachine.ts";
import { Combobox, ComboboxEmpty, ComboboxItem, ComboboxList, ComboboxPopup, ComboboxSearchInput, ComboboxTrigger } from "./components/ui/combobox";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./components/ui/tooltip";
import { shortcutLabelForCommand } from "./keybindings";
import { cn } from "./lib/utils";
import { ExecutionMachineNotice } from "./executionMachine.tsx";
import { useFleetFeed } from "./fleet/useFleetFeed.ts";
import { findLocalFleetMachine } from "./fleet/localMachine.ts";
import { machineSample } from "./hostLoad.ts";
import { useClient } from "./host/HostProvider.tsx";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "./i18n/index.ts";
import { useResolvedKeybindings } from "./keybindingsStore";
import { repositoryGroupingKeyOf } from "@goat2/contracts";
import { clearRemoteNewThreadOptions, GOAT2_SCRATCH_PROJECT_ID, newThreadProject, projectMatchesActiveDraft, readLocalHostProjects, readNewThreadDraft, setRemoteNewThreadOptions, targetNewThread, targetNewThreadMachine, useListedProjects, useNewThreadDraft } from "./newThreadDraft";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import {
  loadMachineProjects,
  newThreadMachineGroups,
  newThreadMachineRows,
  projectTitles,
  readMachineProjects,
  readRecentNewThreadMachines,
  recordRecentNewThreadMachine,
  setMachineProjects,
  subscribeMachineProjects,
  THIS_MACHINE_KEY,
  type MachineProjectsEntry,
  type NewThreadMachineItem,
  type NewThreadMachineRow,
} from "./newThreadMachines";

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

/** What a person reads under a machine's name: whether it can take the thread, else why not, then how busy it is. */
export function machineStatusText(row: NewThreadMachineRow, t: Translate): string {
  if (row.reconnecting) return t("fleet.status.reconnecting");
  if (row.linkConnecting) return t("fleet.add.connectingShort");
  switch (row.state) {
    case "online": {
      const parts = [row.health === "critical" ? t("newThread.machine.overloaded") : row.health === "elevated" ? t("newThread.machine.underLoad") : t("common.machinesStatusOnline")];
      if (row.attention > 0) parts.push(t("newThread.machine.needsYouCount", { count: row.attention }));
      if (row.running > 0) parts.push(t("fleet.status.runningCount", { count: row.running }));
      if (row.held > 0) parts.push(t("newThread.machine.heldCount", { count: row.held }));
      return parts.join(" · ");
    }
    case "offline":
      return t("fleet.status.offline");
    case "goat_off":
    case "switched_off":
      return t("fleet.status.switchedOff");
    case "update_needed":
      return t("fleet.status.updateAvailable");
    case "blocked":
      return t("fleet.status.needsAttention");
    default:
      return t("fleet.status.unknown");
  }
}

function statusDotClass(row: NewThreadMachineRow): string {
  if (!row.available) return "bg-muted-foreground/40";
  if (row.health === "critical") return "bg-destructive";
  if (row.health === "elevated" || row.attention > 0) return "bg-warning";
  return "bg-success";
}

/** At most this many project names on a row; the rest are counted. */
const ROW_PROJECT_NAMES = 3;

/** The row's project line: the machine's project names, "No projects", or nothing while unknown. */
export function machineProjectsText(titles: ReadonlyArray<string> | null, loading: boolean, t: Translate): string | null {
  if (titles === null) return loading ? t("newThread.machine.projectsLoading") : null;
  if (titles.length === 0) return t("newThread.machine.noProjects");
  const shown = titles.slice(0, ROW_PROJECT_NAMES).join(", ");
  return titles.length > ROW_PROJECT_NAMES ? shown + " " + t("newThread.machine.moreProjects", { count: titles.length - ROW_PROJECT_NAMES }) : shown;
}

function MachineProjectsLine({ text }: { readonly text: string | null }) {
  if (text === null) return null;
  return <span className="flex min-w-0 items-center gap-1 text-muted-foreground text-xs" data-machine-projects="">
    <FolderIcon aria-hidden="true" className="size-3 shrink-0" />
    <span className="truncate">{text}</span>
  </span>;
}

/** Delay before a slow remote options fetch shows an actionable waiting message instead of bare loading. */
export const MACHINE_OPTIONS_SLOW_MS = 5000;
/** Bounded automatic retries for retryable remote options errors (e.g. providers still loading). */
export const MACHINE_OPTIONS_RETRY_DELAYS_MS: readonly number[] = [2000, 4000, 6000];

export function NewThreadMachinePicker() {
  const client = useClient();
  const pickerRef = useRef<HTMLDivElement>(null);
  const draft = useNewThreadDraft();
  const { snapshot, live } = useFleetFeed();
  const [retry, setRetry] = useState(0);
  const t = useWebT();
  const [error, setError] = useState<string | null>(null);
  const [retryingReason, setRetryingReason] = useState<string | null>(null);
  const [slowLoading, setSlowLoading] = useState(false);
  const [open, setOpen] = useState(false);
  const openRef = useRef(false);
  const [query, setQuery] = useState("");
  const [recent, setRecent] = useState(readRecentNewThreadMachines);
  const menuProps = useComposerMenuProps();
  const shortcut = shortcutLabelForCommand(useResolvedKeybindings(), "composer.host");
  const projectsByMachine = useSyncExternalStore(subscribeMachineProjects, readMachineProjects, readMachineProjects);
  const listedProjectsAll = useListedProjects();
  const localTitles = listedProjectsAll.filter((p) => p.id !== GOAT2_SCRATCH_PROJECT_ID).map((p) => p.title);
  const dispatchHighlight = useMachineDispatchHighlight();
  const machine = draft.machine;
  const rows = newThreadMachineRows(snapshot, live, findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null, t("newThread.thisMachine"));
  // The chosen machine left the fleet list: it stays shown (disabled) so the control never names another machine.
  const chosen: NewThreadMachineRow = machine
    ? (rows.find((row) => row.key === machine.nodeId) ?? { ...rows[0], key: machine.nodeId, machine, name: machine.name || machine.nodeId, state: "offline", available: false, needsConnect: false, linkConnecting: false, running: 0, attention: 0, held: 0, health: "ok" })
    : rows[0];
  const chosenConfirmedOffline = snapshot !== null && machine !== null && !chosen.available;
  const chosenStatusText = chosenConfirmedOffline ? machineStatusText(chosen, t) : null;
  // ratchet-allow react-effect-hooks -- synchronize options with the selected remote host, hold focus interest (#5517), clear stale options when offline, and discard stale replies
  useEffect(() => {
    setError(null);
    setRetryingReason(null);
    setSlowLoading(false);
    if (!machine) return;
    clearRemoteNewThreadOptions(machine);
    if (chosenConfirmedOffline) return;
    let active = true;
    let attempt = 0;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let slowTimer: ReturnType<typeof setTimeout> | undefined;
    const releaseInterest = client.holdMachineInterest?.(machine, "focus", { open: true });
    const armSlowTimer = () => {
      if (slowTimer !== undefined) clearTimeout(slowTimer);
      slowTimer = setTimeout(() => {
        if (active) setSlowLoading(true);
      }, MACHINE_OPTIONS_SLOW_MS);
    };
    const fail = (message: string) => {
      setRetryingReason(null);
      setSlowLoading(false);
      setError(message);
    };
    const fetchOptions = () => {
      armSlowTimer();
      void client.command({ type: "get_machine_new_thread_options", machine }).then((result) => {
        if (!active) return;
        if (slowTimer !== undefined) { clearTimeout(slowTimer); slowTimer = undefined; }
        const options = result.value?.machineNewThreadOptions;
        if (!result.ok || !options) {
          const message = (result.error?.message ? localizeHostError(result.error.message) : null) ?? t("newThread.machineOptionsError");
          const retryDelay = result.error?.retryable === true ? MACHINE_OPTIONS_RETRY_DELAYS_MS[attempt] : undefined;
          if (retryDelay !== undefined) {
            attempt += 1;
            setRetryingReason(message);
            setSlowLoading(false);
            retryTimer = setTimeout(() => {
              if (active) fetchOptions();
            }, retryDelay);
            return;
          }
          fail(message);
          return;
        }
        setRetryingReason(null);
        setSlowLoading(false);
        setRemoteNewThreadOptions(machine, options.projects, options.providers, options.worktreeProjectIds, options.addProject === true);
        setMachineProjects(machine.nodeId, { status: "ready", at: Date.now(), titles: projectTitles(options.projects), projects: options.projects.filter((p) => !p.archivedAt && !p.deletedAt), addProject: options.addProject === true });
      }).catch((reason: unknown) => {
        if (!active) return;
        if (slowTimer !== undefined) { clearTimeout(slowTimer); slowTimer = undefined; }
        fail(reason instanceof Error ? reason.message : t("newThread.machineOptionsError"));
      });
    };
    fetchOptions();
    return () => {
      active = false;
      if (retryTimer !== undefined) clearTimeout(retryTimer);
      if (slowTimer !== undefined) clearTimeout(slowTimer);
      releaseInterest?.();
    };
  }, [client, machine?.nodeId, chosenConfirmedOffline, retry]);
  const listed = machine && !rows.some((row) => row.key === machine.nodeId) ? [...rows, chosen] : rows;
  // The dispatcher targets this picker only for a user-assigned composer.cycleHost binding.
  // Read the draft at dispatch time so quick consecutive presses do not use a stale render.
  // ratchet-allow react-effect-hooks -- subscribe the mounted picker to the shortcut dispatcher's DOM event
  useEffect(() => {
    const cycle = (event: Event) => {
      if (!(event.target instanceof Node) || !pickerRef.current?.contains(event.target)) return;
      const available = listed.filter((row) => row.available);
      if (available.length < 2) return;
      const current = readNewThreadDraft().machine?.nodeId ?? THIS_MACHINE_KEY;
      const next = available[(available.findIndex((row) => row.key === current) + 1) % available.length];
      if (!next) return;
      setRecent(recordRecentNewThreadMachine(next.key));
      targetNewThreadMachine(next.machine);
    };
    document.addEventListener("goat2:cycle-composer-host", cycle);
    return () => document.removeEventListener("goat2:cycle-composer-host", cycle);
  });
  const activeProject = newThreadProject(draft);
  const activeRealProject = activeProject.id === GOAT2_SCRATCH_PROJECT_ID ? null : activeProject;
  const activeRepoKey = activeRealProject?.repositoryIdentity ? repositoryGroupingKeyOf(activeRealProject.repositoryIdentity) : null;
  const siblingLocalCheckouts =
    !machine && activeRepoKey !== null
      ? listedProjectsAll.filter(
          (p) =>
            p.id !== GOAT2_SCRATCH_PROJECT_ID &&
            p.repositoryIdentity != null &&
            repositoryGroupingKeyOf(p.repositoryIdentity) === activeRepoKey,
        )
      : [];
  // GOAT 1 shows no machine control while this is the only machine (shouldShowEnvironmentIndicator),
  // unless the active grouped repository has multiple local checkouts to switch between.
  if (listed.length <= 1 && siblingLocalCheckouts.length < 2 && !draft.blocked) return null;
  const entryOf = (row: NewThreadMachineRow): MachineProjectsEntry | null => (row.machine ? (projectsByMachine.get(row.machine.nodeId) ?? null) : null);
  const titlesOf = (row: NewThreadMachineRow): ReadonlyArray<string> | null => {
    if (row.key === THIS_MACHINE_KEY) return localTitles;
    const entry = entryOf(row);
    return entry?.status === "ready" ? entry.titles : null;
  };
  const missesActiveProject = (row: NewThreadMachineRow): boolean => {
    if (!activeRealProject || !row.available || row.key === chosen.key) return false;
    if (row.key === THIS_MACHINE_KEY) return !projectMatchesActiveDraft(activeRealProject, readLocalHostProjects().projects);
    const entry = entryOf(row);
    if (entry?.status !== "ready" || entry.projects === undefined) return false;
    return !projectMatchesActiveDraft(activeRealProject, entry.projects);
  };
  const groups = newThreadMachineGroups(listed, query, recent, (row) => titlesOf(row) ?? []);
  const allItems = newThreadMachineGroups(listed, "", recent);
  // Opening the list wakes up to 4 online idle peers (#5517 Bug 3) and queries each peer's projects only after
  // openMachine resolves while the list is still open so a slow dial never caches a transient error.
  const loadProjects = () => {
    const queryProjects = async (target: MachineRef) => {
      const result = await client.command({ type: "get_machine_new_thread_options", machine: target });
      const opts = result.ok ? result.value?.machineNewThreadOptions : undefined;
      return opts ? { projects: opts.projects, addProject: opts.addProject === true } : null;
    };
    const readyRemote = listed.flatMap((row) => (row.available && !row.needsConnect && row.machine ? [row.machine] : []));
    if (readyRemote.length > 0) void loadMachineProjects(readyRemote, queryProjects);
    const idlePeers = listed.flatMap((row) => (row.needsConnect && row.machine ? [row.machine] : [])).slice(0, 4);
    for (const peer of idlePeers) {
      void Promise.resolve(client.openMachine?.(peer)).then(
        () => {
          if (openRef.current) void loadMachineProjects([peer], queryProjects);
        },
        () => undefined,
      );
    }
  };
  const chosenItem: NewThreadMachineItem = { value: chosen.key, label: chosen.name, row: chosen };
  const isHighlighted = dispatchHighlight !== null && chosen.machine?.nodeId === dispatchHighlight.nodeId;
  const pick = (row: NewThreadMachineRow) => {
    if (!row.available) return;
    setOpen(false);
    setQuery("");
    clearMachineDispatchHighlight();
    setRecent(recordRecentNewThreadMachine(row.key));
    // Remote group target memory is updated only once remote options resolve or a checkout is chosen,
    // so a failed/timed-out machine fetch never destroys the last working remembered target.
    targetNewThreadMachine(row.machine as MachineRef | null);
  };
  const selectLocalCheckout = (project: (typeof siblingLocalCheckouts)[number], closePopup: boolean) => {
    if (closePopup) {
      setOpen(false);
      setQuery("");
    }
    targetNewThread(
      { environmentId: GOAT2_ENVIRONMENT_ID, projectId: project.id },
      draft.logicalProjectKey ?? activeRepoKey,
    );
  };
  const selectedVolumeWarning = machineSample(snapshot, live, machine?.nodeId ?? null)?.foldersNotResponding?.[0] ?? null;
  const selectedVolumeWarningText = selectedVolumeWarning
    ? selectedVolumeWarning.hint.includes(selectedVolumeWarning.path)
      ? `${chosen.name}: ${selectedVolumeWarning.hint}`
      : t("newThread.machineVolumeWarning", {
          machine: chosen.name,
          path: selectedVolumeWarning.path,
          hint: selectedVolumeWarning.hint,
        })
    : null;
  const baseTooltip = chosenStatusText ? `${chosen.name} (${chosenStatusText})` : chosen.name;
  const tooltip = shortcut ? baseTooltip + " · " + shortcut : baseTooltip;
  const retryBtn = <button type="button" onClick={() => setRetry((n) => n + 1)} className="underline">{t("status.action.retry")}</button>;
  return <div ref={pickerRef} className="flex min-w-0 flex-wrap items-center gap-1 text-xs text-muted-foreground" data-new-thread-machine-picker="">
    {draft.blocked && <ExecutionMachineNotice resolved={draft.blocked} onLocal={() => pick(rows[0])}
      onChoose={() => { openRef.current = true; setOpen(true); loadProjects(); }} />}
    <Combobox
      items={allItems}
      filteredItems={groups}
      autoHighlight
      open={open}
      onOpenChange={(next) => { openRef.current = next; setOpen(next); if (next) loadProjects(); else setQuery(""); }}
      value={chosenItem}
      itemToStringLabel={(item: NewThreadMachineItem) => item.label}
      isItemEqualToValue={(a: NewThreadMachineItem, b: NewThreadMachineItem) => a.row.key === b.row.key}
      onValueChange={(item: NewThreadMachineItem | null) => { if (item) pick(item.row); }}
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <ComboboxTrigger
              render={<ComposerControl size="xs" />}
              className={cn(
                "min-w-0 max-w-full active:scale-100",
                chosen.machine && !chosenConfirmedOffline && "text-foreground",
                isHighlighted && "ring-1 ring-ring/50",
              )}
              aria-label={t("newThread.runOn")}
              data-composer-shortcut="composer.host"
              data-composer-context-control
              data-machine-highlighted={isHighlighted ? "true" : undefined}
              data-machine-remote={chosen.machine ? "true" : undefined}
              data-machine-unavailable={chosenConfirmedOffline ? "true" : undefined}
            />
          }
        >
          <EnvironmentMachineIcon kind={chosen.machine ? "server" : "laptop"} className="size-3 shrink-0" />
          <ComposerContextLabel collapseWhenCompact={false}>{chosen.machine ? <span className={chosenConfirmedOffline ? "font-medium" : "font-medium text-foreground"}>{chosen.name}</span> : chosen.name}</ComposerContextLabel>
          {chosenStatusText ? <span data-machine-trigger-status="" className="shrink-0">· {chosenStatusText}</span> : null}
          <ComposerControlChevron size="xs" />
        </TooltipTrigger>
        <TooltipPopup side="top">{tooltip}</TooltipPopup>
      </Tooltip>
      <ComboboxPopup side="top" align="start" className="w-80 overflow-hidden !bg-[var(--surface-popover)]" {...menuProps}>
        {siblingLocalCheckouts.length >= 2 ? (
          <div
            className="border-b border-border/60 p-1"
            role="radiogroup"
            aria-label={t("newThread.checkouts")}
            data-group-checkout-switcher=""
          >
            <div className="px-2 py-1 font-medium text-muted-foreground text-xs">{t("newThread.checkouts")}</div>
            {siblingLocalCheckouts.map((checkout, idx) => {
              const selected = checkout.id === activeRealProject?.id;
              const isTabStop = selected || (!siblingLocalCheckouts.some((c) => c.id === activeRealProject?.id) && idx === 0);
              return (
                <button
                  key={checkout.id}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  tabIndex={isTabStop ? 0 : -1}
                  data-group-checkout-option={checkout.id}
                  onMouseDown={(event) => { event.preventDefault(); }}
                  onKeyDown={(event) => {
                    if (event.key !== "ArrowDown" && event.key !== "ArrowUp" && event.key !== "Home" && event.key !== "End") return;
                    event.preventDefault();
                    const container = event.currentTarget.parentElement;
                    const buttons = container ? Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]')) : [];
                    if (buttons.length === 0) return;
                    const nextIdx =
                      event.key === "Home"
                        ? 0
                        : event.key === "End"
                          ? buttons.length - 1
                          : event.key === "ArrowDown"
                            ? (idx + 1) % buttons.length
                            : (idx - 1 + buttons.length) % buttons.length;
                    const nextCheckout = siblingLocalCheckouts[nextIdx];
                    if (nextCheckout) selectLocalCheckout(nextCheckout, false);
                    buttons[nextIdx]?.focus();
                  }}
                  onClick={() => selectLocalCheckout(checkout, true)}
                  className="flex w-full cursor-pointer items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                >
                  <FolderIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate font-medium">{checkout.title}</span>
                    <span className="truncate text-muted-foreground text-xs">{checkout.workspaceRoot}</span>
                  </span>
                  {selected ? <CheckIcon aria-hidden="true" className="size-3.5 shrink-0" /> : null}
                </button>
              );
            })}
          </div>
        ) : null}
        <ComboboxSearchInput
          aria-label={t("newThread.machine.search")}
          placeholder={t("newThread.machine.search")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <ComboboxEmpty>{t("newThread.machine.empty")}</ComboboxEmpty>
        <ComboboxList scrollAreaClassName="max-h-80">
          {(group: { value: "recent" | "all"; items: NewThreadMachineItem[] }) => (
            <ComboboxPrimitive.Group key={group.value} items={group.items} className="pb-1">
              <ComboboxPrimitive.GroupLabel className="px-2 py-1.5 font-medium text-muted-foreground text-xs">
                {group.value === "recent" ? t("newThread.machine.recent") : t("newThread.runOn")}
              </ComboboxPrimitive.GroupLabel>
              <ComboboxPrimitive.Collection>
                {(item: NewThreadMachineItem) => {
                  const rowMachine = item.row.machine;
                  const rowTitles = titlesOf(item.row);
                  const rowEntry = entryOf(item.row);
                  const showAddOnMachine =
                    item.row.available &&
                    rowMachine !== null &&
                    rowEntry?.status === "ready" &&
                    rowEntry.addProject !== false &&
                    ((activeRealProject && missesActiveProject(item.row)) || rowTitles?.length === 0);
                  return (
                    <ComboboxItem
                      key={item.value}
                      hideIndicator
                      value={item}
                      disabled={!item.row.available}
                      className={cn(!item.row.available && "opacity-60")}
                      data-machine-row={item.row.key}
                    >
                      <span className="relative mt-0.5 inline-flex shrink-0 self-start">
                        <EnvironmentMachineIcon kind={item.row.machine ? "server" : "laptop"} className="size-4" />
                        <span aria-hidden="true" className={cn("absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full ring-1 ring-popover", statusDotClass(item.row))} />
                      </span>
                      <span className="flex min-w-0 flex-1 flex-col" data-machine-row-text="">
                        <span className="truncate">{item.row.name}</span>
                        <span className="truncate text-muted-foreground text-xs">{machineStatusText(item.row, t)}</span>
                        {item.row.available ? <MachineProjectsLine text={machineProjectsText(rowTitles, rowEntry?.status === "loading", t)} /> : null}
                        {activeRealProject && missesActiveProject(item.row) ? <span className="truncate text-muted-foreground text-xs" data-machine-project-absence="">{t("newThread.machine.startsWithoutProject", { project: activeRealProject.title })}</span> : null}
                      </span>
                      {showAddOnMachine ? (
                        <Tooltip>
                          <TooltipTrigger
                            render={
                              <button
                                type="button"
                                data-machine-add-project={rowMachine.nodeId}
                                aria-label={t("newThread.addProject.sourcesOn", { name: item.row.name })}
                                onMouseDown={(event) => { event.preventDefault(); event.stopPropagation(); }}
                                onClick={(event) => {
                                  event.preventDefault();
                                  event.stopPropagation();
                                  setOpen(false);
                                  setQuery("");
                                  openCommandPalette({ open: "add-project", machine: rowMachine });
                                }}
                                className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
                              />
                            }
                          >
                            <FolderPlusIcon aria-hidden="true" className="size-3.5 shrink-0" />
                          </TooltipTrigger>
                          <TooltipPopup side="top">{t("newThread.addProject.sourcesOn", { name: item.row.name })}</TooltipPopup>
                        </Tooltip>
                      ) : null}
                      {item.row.key === chosen.key ? <CheckIcon aria-hidden="true" className="size-3.5 shrink-0" /> : null}
                    </ComboboxItem>
                  );
                }}
              </ComboboxPrimitive.Collection>
            </ComboboxPrimitive.Group>
          )}
        </ComboboxList>
      </ComboboxPopup>
    </Combobox>
    {isHighlighted ? <span role="status" aria-live="polite" className="sr-only">{t("newThread.machine.willRunOn", { name: chosen.name })}</span> : null}
    {chosenStatusText ? (
      <span role="status" data-machine-offline-notice="">
        {chosen.name}: {chosenStatusText}{" "}
        <button type="button" onClick={() => pick(rows[0])} className="underline">{t("newThread.thisMachine")}</button>
      </span>
    ) : null}
    {machine && !chosenConfirmedOffline && error ? <span role="alert" data-machine-options-error="">{error} {retryBtn}</span> : null}
    {machine && !chosenConfirmedOffline && !error && !draft.remoteProviders ? (
      retryingReason ? (
        <span role="status" data-machine-options-retrying="">{t("newThread.machineOptionsRetrying", { reason: retryingReason })} {retryBtn}</span>
      ) : slowLoading ? (
        <span role="status" data-machine-options-slow="">{t("newThread.machineOptionsSlow", { machine: chosen.name })} {retryBtn}</span>
      ) : (
        <span>{t("newThread.machineOptionsLoading")}</span>
      )
    ) : null}
    {selectedVolumeWarningText ? (
      <span role="status" data-machine-volume-warning="" className="text-warning">
        {selectedVolumeWarningText}
      </span>
    ) : null}
  </div>;
}
