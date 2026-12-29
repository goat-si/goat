// FakeHost layer 2: the scene setters tests and demo scenes use (keybindings, appearance, fleet, phones, bots,
// memory, disk, LAN, secrets, computer use, identity, tailnet, code join, SSH).
import { fakeWorktreeInventory } from "../fakeWorktreeInventory.ts";
import type { AppearanceLayoutSlots, AppearanceThemeReview, BotWorkRow, EnvironmentThemeRecord, ProjectCloneSnapshot, StorageCompaction, StorageMeasurement, VaultFenceHostStatus } from "@goat2/contracts-rs";
import type { KeybindingEntry } from "@goat2/contracts-rs";
import type { AccountJoinApprovalRequest,ClientAppearanceSettings,ComputerUsePermissions,DirectMode,FleetMachineUsage,FleetSnapshot,LanConnectionsStatus,MachineIdentity,MachineInvite,MachineRef,ManagedSecretEntry,PoolOwner,SshHostEntry,TailnetPeerList,CodeJoinRequest,CodeJoinOutcome } from "@goat2/contracts-rs";
import { FakeMemory,type MemorySceneKind } from "../fakeMemory.ts";
import { FakeArtifacts } from "../fakeArtifacts.ts";
import {
  composerSkillToWire,
  DEFAULT_FAKE_COMPOSER_SKILLS,
  DEFAULT_FAKE_DESKTOP_APPS,
  type ComposerSkillEntry,
} from "@goat2/client";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { ClientFrame,CommandResult,DesktopAppsListing,DevImportReport,DevImportStatus,HostFrame,HostSettings } from "../wire.ts";
import { type FakeWorld } from "./types.ts";
import { item } from "./helpers.ts";
import { FakeHostState } from "./state.ts";
import type { FakeMachineLedger } from "./usageScope.ts";
import type { FakeOnePassword } from "./onePasswordScene.ts";
import { FakeProjectServers } from "./projectServersScene.ts";
import type { CommandValue, OrchestrationRequest, ThreadGroup } from "@goat2/contracts-rs";
import { applyGroupChange, orderedGroups } from "./threadGroups.ts";
import { FakeCloudAgents, withLocalWork } from "../fakeCloudAgents.ts";
import { demoRoutineComputers, FakeRoutines, type FakeRoutineComputer } from "../fakeRoutines.ts";
import { FakeExternalJobs, withExternalJobs, type FakeJob } from "../fakeExternalJobs.ts";
import { seedDemoCodexHooksEntries } from "./codexHooks.ts";
import type { CodexHooksListEntry, CodexHooksStatus } from "@goat2/contracts-rs";

export abstract class FakeHostScenes extends FakeHostState {

  /** Advertise persistence only for the selected model in this test host. */
  enablePersistenceScene(threadId: string) {
    const selection = this.world.threads[threadId]?.card.engine.modelSelection;
    const providers = this.world.providers;
    const entry = providers?.entries.find((p) => p.instanceId === selection?.instanceId);
    if (!selection || !providers || !entry) throw new Error("Missing persistence fixture provider");
    // The demo accounts share model objects. Clone before editing the selected account.
    const probe = structuredClone(entry.probe);
    const model = probe.models.find((m) => m.slug === selection.model);
    if (!model) throw new Error("Missing persistence fixture model");
    model.shortName = "Demo";
    const descriptors = model.capabilities?.optionDescriptors ?? [];
    model.capabilities = { ...model.capabilities, optionDescriptors: [
      ...descriptors.filter((d) => d.id !== "persistenceMode"),
      { type: "boolean", id: "persistenceMode", label: "Persistence mode" },
    ] };
    entry.probe = probe;
    providers.run({ type: "refresh_providers", instanceId: entry.instanceId });
  }

  /**
   * Demo preset "models" (Wave 5E composer controls): a model catalog with every control the composer shows. Claude
   * signs in with Opus offering effort, Ultracode, Fast and a 200K / 1M context; Haiku keeps no options. Codex's models
   * add Cyber Access and Persistence mode; Cursor's Composer 2 adds a thinking switch and a context window.
   */
  serveRichModelCatalog() {
    const providers = this.world.providers;
    if (!providers) throw new Error("Missing demo providers");
    type Descriptors = NonNullable<NonNullable<ServerProviderEntry["probe"]["models"][number]["capabilities"]>["optionDescriptors"]>;
    const context: Descriptors[number] = { type: "select", id: "contextWindow", label: "Context", currentValue: "200k",
      options: [{ id: "200k", label: "200K", isDefault: true }, { id: "1m", label: "1M" }] };
    const enrich: Record<string, (slug: string, descriptors: Descriptors) => Descriptors | null> = {
      claudeAgent: (slug) => slug === "claude-haiku-5-5" ? null : [
        { type: "select", id: "effort", label: "Reasoning", currentValue: "high", options: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium" },
          { id: "high", label: "High", isDefault: true }, { id: "xhigh", label: "Extra High" }] },
        { type: "boolean", id: "ultracode", label: "Ultracode", currentValue: false },
        { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: false },
        context,
      ],
      codex: (_slug, descriptors) => [...descriptors.filter((d) => d.id !== "persistenceMode" && d.id !== "cyberAccessProgram"),
        { type: "select", id: "cyberAccessProgram", label: "Cyber Access", currentValue: "standard", options: [
          { id: "standard", label: "Standard", description: "Default boundary", isDefault: true }, { id: "trusted", label: "Trusted", description: "Security research session" }] },
        { type: "boolean", id: "persistenceMode", label: "Persistence mode" }],
      cursor: (slug) => slug === "composer-2" ? [{ type: "boolean", id: "thinking", label: "Thinking", currentValue: true },
        { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: true }, context] : null,
    };
    for (const entry of providers.entries) {
      const change = enrich[entry.driver];
      if (!change || !entry.enabled) continue;
      const probe = structuredClone(entry.probe);
      for (const model of probe.models) {
        const next = change(model.slug, model.capabilities?.optionDescriptors ?? []);
        if (next) model.capabilities = { ...model.capabilities, optionDescriptors: next };
      }
      if (entry.driver === "claudeAgent") {
        probe.status = "ready";
        probe.auth = { status: "authenticated", label: "Claude Max", email: "you@example.com" };
        delete probe.message;
      }
      entry.probe = probe;
      providers.run({ type: "refresh_providers", instanceId: entry.instanceId });
    }
  }


  /** Tests: enable the Proactive Bot demo scene with a seeded briefing, pending draft, and audit receipts. */
  enableProactiveScene() {
    const nowMs = this.proactiveNowMs();
    const next = this.proactiveStore.seedDemoScene(
      this.proactiveSettings(),
      nowMs,
      this.proactiveMainBotId(),
      this.proactiveDemoThreadId(),
    );
    this.settings = { ...this.settings, proactiveBot: next };
    for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
    this.emitProactiveChanged();
    // The conversational side of the briefing, as the host posts it: a result with no run, source proactive.
    this.postProactiveMessage(
      "Start with **PR #4812**. Its checks failed and your review was requested.\n\n" +
        "- [PR #4812](https://github.com/goat-si/goat/pull/4812) fails the integration check on host-ws\n" +
        "- [Release v2.4.1](https://github.com/goat-si/goat/releases/tag/v2.4.1) shipped overnight\n\n" +
        "Want me to look into the failing check?",
    );
    this.postProactiveMessage(
      "Hold off on testing v2.4.1. Its [signing run](https://github.com/goat-si/goat/actions/runs/9021) just failed.",
    );
  }

  /** Tests and demo scenes: a proactive message on the main bot's thread. */
  postProactiveMessage(text: string): void {
    const bot = this.world.bots.find((b) => b.role === "main");
    const thread = bot ? this.world.threads[bot.sessionThreadId] : undefined;
    if (!thread) return;
    this.append(thread, { type: "user.notified", runId: null, kind: "result", source: "proactive", text });
    this.touch(thread, {});
  }

  /** Tests and demo scenes: the person pauses proactive messages for four hours by telling the main bot. */
  pauseProactiveByTalking(): void {
    const bot = this.world.bots.find((b) => b.role === "main");
    const thread = bot ? this.world.threads[bot.sessionThreadId] : undefined;
    if (!thread) return;
    const id = `proactive-pause-${thread.lines.length + 1}`;
    const at = this.opts.now();
    const reply = "Done. I'll stay quiet for the next 4 hours.";
    this.append(thread, { type: "input.accepted", inputId: `in-${id}`, from: { kind: "user" }, mode: "followup", text: "Pause these for 4 hours.", clientRequestId: id });
    this.append(thread, { type: "run.started", runId: `run-${id}`, inputIds: [`in-${id}`], generation: 1, engineRef: null });
    this.settings = { ...this.settings, proactiveBot: { ...this.proactiveSettings(), paused: false, pausedUntilMs: this.proactiveNowMs() + 4 * 60 * 60_000 } };
    for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
    this.emitProactiveChanged();
    this.append(thread, { type: "item.completed", runId: `run-${id}`, engineLocator: null, item: item(thread.card.id, `run-${id}`, `it-${id}`, at, { type: "assistant_message", messageId: `m-${id}`, text: reply, streaming: false }) });
    this.append(thread, { type: "run.finished", runId: `run-${id}`, outcome: "completed" });
    this.touch(thread, { latestAnswerExcerpt: reply, latestRunCompletedAt: at, latestRunOutcome: "completed" });
  }

  /** The custom keybindings the fake host holds (tests). */
  getKeybindings(): ReadonlyArray<KeybindingEntry> {
    return this.keybindings;
  }

  /** Tests: the host file as another window left it (`null`: no file yet). */
  setKeybindingsFile(rules: ReadonlyArray<KeybindingEntry> | null): void {
    this.keybindingsFileExists = rules !== null;
    this.keybindings = rules === null ? [] : rules.map((rule) => ({ ...rule }));
  }

  /** Tests and `?fake=bot-channels`: advertise `host_status.botChannels` and `sidecars`, and serve fake `bot_channel` commands. */
  enableBotChannelsScene(served = true): void {
    this.botChannelsServed = served;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** Tests & `?fake=codex-hooks`: advertise `host_status.codexHooks` and serve fake `codex_hooks` commands. */
  enableCodexHooksScene(
    entries: ReadonlyArray<CodexHooksListEntry> = seedDemoCodexHooksEntries(),
    options?: { readonly bypassHookTrust?: boolean; readonly nextUpdateStatus?: CodexHooksStatus | null },
  ): void {
    this.codexHooksState.served = true;
    this.codexHooksState.bypassHookTrust = options?.bypassHookTrust === true;
    this.codexHooksState.nextUpdateStatus = options?.nextUpdateStatus ?? null;
    this.codexHooksState.entries = entries.map((entry) => ({
      ...entry,
      hooks: entry.hooks.map((h) => ({ ...h })),
      warnings: [...entry.warnings],
      errors: entry.errors.map((e) => ({ ...e })),
    }));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** Tests: force the next `codex_hooks` update to return `conflict` or `overridden`. */
  setNextCodexHooksUpdateStatus(status: CodexHooksStatus | null): void {
    this.codexHooksState.nextUpdateStatus = status;
  }

  /** Whether host_status advertises keybindings and the frames are answered (an older host: false). */
  setKeybindingsServed(served: boolean): void {
    this.keybindingsServed = served;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** Read or replace the fake host's persisted client appearance state (tests & demo sync). */
  getAppearance(): ClientAppearanceSettings {
    return this.appearance;
  }

  setAppearance(next: ClientAppearanceSettings): void {
    this.appearance = next;
  }

  /** Tests: a host from before the Theme Studio. */
  setThemeStudioSupported(supported: boolean): void {
    this.themeStudioSupported = supported;
  }

  /** Tests: an agent or another window changed appearance; the host stores it and pushes it to every window. */
  pushAppearance(next: ClientAppearanceSettings): void {
    this.appearance = next;
    this.emit({ type: "appearance_updated", appearance: next });
  }

  /**
   * Tests: an agent's appearance.theme_set as the host applies it (goat2-host-kit appearance_review.rs): the current
   * look becomes the review baseline unless a review is open, the deadline is kept on a later write, and every window
   * gets the stored value.
   */
  agentAppearanceWrite(change: { readonly theme?: EnvironmentThemeRecord | null; readonly layout?: AppearanceLayoutSlots }, reviewMs = 15_000): AppearanceThemeReview {
    const now = Date.parse(this.opts.now());
    const next: ClientAppearanceSettings = { ...this.appearance };
    const history = [...(next.themeHistory ?? [])];
    let review = next.themeReview;
    if (!review) {
      const snapshotId = "fake-base-" + now;
      history.unshift({
        id: snapshotId,
        savedAt: new Date(now).toISOString(),
        ...(next.themeId ? { themeId: next.themeId } : {}),
        ...(next.environmentTheme ? { environmentTheme: next.environmentTheme } : {}),
        ...(next.layout ? { layout: next.layout } : {}),
      });
      review = { generation: 0, snapshotId, expiresAt: new Date(now + reviewMs).toISOString(), applied: {} };
    }
    if (change.theme) {
      next.environmentTheme = change.theme;
      next.themeId = change.theme.id;
    } else if (change.theme === null) {
      if (next.environmentTheme && next.themeId === next.environmentTheme.id) delete next.themeId;
      delete next.environmentTheme;
    }
    if (change.layout) {
      if (Object.keys(change.layout).length > 0) next.layout = change.layout;
      else delete next.layout;
    }
    const generation = (next.themeReviewGeneration ?? 0) + 1;
    next.themeReviewGeneration = generation;
    next.themeHistory = history.slice(0, 10);
    const applied = {
      ...(next.themeId ? { themeId: next.themeId } : {}),
      ...(next.environmentTheme ? { environmentThemeUpdatedAt: next.environmentTheme.updatedAt } : {}),
      ...(next.layout ? { layout: next.layout } : {}),
    };
    next.themeReview = { generation, snapshotId: review.snapshotId, expiresAt: review.expiresAt, applied };
    this.pushAppearance(next);
    return next.themeReview;
  }

  setAppearanceSyncSupported(supported: boolean): void {
    this.appearanceSyncSupported = supported;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /**
   * Tests: refuse update_appearance like the host refuses theme CSS its sanitizer rejects (client_patch.rs): every
   * update, or only those carrying theme CSS that contains cssIncludes. Null accepts again.
   */
  refuseAppearanceUpdates(message: string | null, cssIncludes?: string): void {
    this.appearanceUpdateRefusal = message === null ? null : { message, ...(cssIncludes !== undefined ? { cssIncludes } : {}) };
  }

  /** Tests: answer update_appearance only once gate settles, in the order received; null answers at once again. */
  holdAppearanceUpdates(gate: Promise<void> | null): void {
    this.appearanceUpdateGate = gate;
  }
  enableWorktreeInventoryScene(removalAvailable = true) { this.worktreeInventory = fakeWorktreeInventory(); this.worktreeRemovalAvailable = removalAvailable; }
  setProjectClones(clones: ProjectCloneSnapshot[]) {
    this.projectClones = clones;
    for (const subId of this.projectCloneSubs) this.emit({ type: "project_clones", subId, clones });
  }
  /** The settings as the host holds them now (tests read them). */
  settingsSnapshot(): HostSettings { return this.settings; }

  protected emitFleetSummary(subId: string, snapshot: FleetSnapshot) {
    const seq = this.fleetSummarySubs.get(subId) ?? 1;
    const homeNodeId = snapshot.home?.nodeId ?? snapshot.controlPlane?.homeNodeId;
    const machines = snapshot.machines.map((m) => ({
      machine: m.status.machine,
      state: m.status.state,
      ...(m.status.path !== undefined ? { path: m.status.path } : {}),
      ...(m.work?.running !== undefined ? { running: m.work.running } : {}),
      ...(m.work?.attention !== undefined ? { waiting: m.work.attention } : {}),
      ...(m.cached === true ? { cached: true } : {}),
      ...(m.status.lastSeenAt !== undefined ? { lastSeenAt: m.status.lastSeenAt } : {}),
      ...(m.status.version !== undefined ? { version: m.status.version } : {}),
      ...(m.status.enabled !== undefined ? { enabled: m.status.enabled } : {}),
      ...(m.status.hidden !== undefined ? { hidden: m.status.hidden } : {}),
      ...(m.work?.counters !== undefined ? { counters: m.work.counters } : {}),
      ...(m.liveHeads !== undefined ? { liveHeads: m.liveHeads } : {}),
    }));
    this.emit({
      type: "fleet_summary",
      subId,
      seq,
      machines,
      alertCount: snapshot.alerts?.length ?? 0,
      ...(homeNodeId !== undefined ? { homeNodeId } : {}),
    });
    this.fleetSummarySubs.set(subId, seq + 1);
  }
  protected broadcastFleet(snapshot: FleetSnapshot = this.fleetSnapshot()) {
    for (const subId of this.fleetSubs) this.emit({ type: "fleet", subId, snapshot });
    for (const subId of this.fleetSummarySubs.keys()) this.emitFleetSummary(subId, snapshot);
  }

  /** Turn the fleet feed off as goat2-host does when this machine's device id becomes unusable (e2e/fleet.spec.ts). */
  refuseFleet(reason: string) {
    for (const subId of this.fleetSubs) this.emit({ type: "error", subId, code: "not_available", message: reason });
    this.fleetSubs.clear();
    for (const subId of this.fleetSummarySubs.keys()) this.emit({ type: "error", subId, code: "not_available", message: reason });
    this.fleetSummarySubs.clear();
  }
  showFleetRows(rows: ReadonlyArray<{ name: string; loadPerCore: number; memoryShare: number }>) {
    this.fleetRows = rows;
    this.broadcastFleet();
  }
  showFleetSnapshot(snapshot: FleetSnapshot) {
    this.fleetOverride = snapshot;
    this.broadcastFleet(snapshot);
  }
  /** Whether a scene or test already serves an exact fleet snapshot (demo presets must not hide it). */
  hasFleetOverride(): boolean {
    return this.fleetOverride !== null;
  }
  /** subscribe_fleet_usage subscribers (lane goat2_p6_fleet_usage); the feed is served only after serveFleetUsage(). */
  protected fleetUsageSubs = new Set<string>();
  protected fleetUsageMachines: FleetMachineUsage[] | null = null;
  /** subscribe_thread_groups subscribers (P15-6); the feed is served only after serveThreadGroups(). */
  protected threadGroupSubs = new Set<string>();
  protected threadGroups: ThreadGroup[] | null = null;
  private threadGroupSeq = 0;
  /** Serve subscribe_thread_groups and orchestration_change (host_status.threadGroups) with these groups, as goat2-host does. */
  serveThreadGroups(groups: ThreadGroup[]) {
    this.threadGroups = groups.map((group) => ({ ...group, members: [...group.members] }));
    this.emitThreadGroups();
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** The groups as the host sends them (sidebar order); null while the feed is off. */
  currentThreadGroups(): ThreadGroup[] | null {
    return this.threadGroups === null ? null : orderedGroups(this.threadGroups);
  }
  protected emitThreadGroups() {
    const groups = this.currentThreadGroups();
    if (groups === null) return;
    for (const subId of this.threadGroupSubs) this.emit({ type: "thread_groups", subId, groups });
  }
  /** The person's orchestration_change: a group change, or a force stop (the run ends as a Stop ends it here). */
  protected changeOrchestration(request: OrchestrationRequest, now: string): Omit<CommandResult, "reqId"> {
    if (this.threadGroups === null) return this.fail("not_available", "this host keeps no thread groups");
    if (request.op === "force_stop") {
      const t = this.world.threads[request.input.threadId];
      if (!t) return this.fail("thread_not_found", "No such thread.");
      const runId = t.card.activeRunId ?? undefined;
      const live = runId !== undefined || t.card.status === "running" || t.card.status === "queued";
      if (request.input.runId !== undefined && request.input.runId !== runId) return this.ok(forceStopValue(t.card.id, false, now, request.input.reason));
      if (live) this.stopRun(t);
      return this.ok(forceStopValue(t.card.id, live, now, request.input.reason, runId));
    }
    const change = applyGroupChange(this.threadGroups, request, now, "tg-" + (++this.threadGroupSeq).toString().padStart(4, "0"));
    if (!change.ok) return this.fail(change.reason, change.message);
    this.threadGroups = change.groups;
    queueMicrotask(() => this.emitThreadGroups());
    return this.ok(change.value);
  }
  /** Tests and the demo preset "cloud": cloud agents and the Git steps of a handoff (host_status.cloudAgents). */
  cloudAgents: FakeCloudAgents | null = null;
  serveCloudAgents(scene: FakeCloudAgents = withLocalWork(new FakeCloudAgents())): FakeCloudAgents {
    this.cloudAgents = scene;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    return scene;
  }
  /** Tests and the demo preset "project-servers": the local servers of projects (host_status.projectServers). */
  projectServers: FakeProjectServers | null = null;
  serveProjectServers(scene: FakeProjectServers = new FakeProjectServers()): FakeProjectServers {
    this.projectServers = scene;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    return scene;
  }
  /** Tests and the demo preset "routines": scheduled tasks on this and other computers (host_status.remoteRoutines). */
  serveRoutines(computers: readonly FakeRoutineComputer[] = demoRoutineComputers()): FakeRoutines {
    this.routines = new FakeRoutines((frame) => this.emit(frame), computers);
    this.showFleetSnapshot(this.routines.fleet());
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    return this.routines;
  }
  /** Tests and the demo preset "external-jobs": jobs that an outside agent started (host_status.externalJobs). */
  serveExternalJobs(jobs?: ReadonlyArray<FakeJob>): FakeExternalJobs {
    this.externalJobs = new FakeExternalJobs({
      world: this.world, emit: (frame) => this.emit(frame), onFrame: (listener) => this.frameCbs.add(listener), stop: (thread) => { this.stopRun(thread); this.touch(thread, { status: "idle" }); }, read: (thread) => this.touch(thread, { unread: false }),
    }, jobs ?? withExternalJobs(this.world, new Date(this.opts.now())));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    return this.externalJobs;
  }
  /** Serve subscribe_fleet_usage (host_status.fleetUsage) with these machines, as goat2-host does (P3-2 scene). */
  serveFleetUsage(machines: FleetMachineUsage[]) {
    this.fleetUsageMachines = machines;
    for (const subId of this.fleetUsageSubs) this.emit({ type: "fleet_usage", subId, seq: 1, machines });
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Serve query_usage with machine or fleet (host_status.remoteUsageLedger), as goat2-host reads its peers over Pen 2:
   * each other machine's CLI ledger by node id (or why it has none), with `local` naming this host in the report. */
  serveRemoteUsageLedgers(byNode: Readonly<Record<string, FakeMachineLedger>>, local: MachineRef) {
    this.remoteUsageLedgers = { byNode: { ...byNode }, local };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  serveFleetProviders(byNode: Readonly<Record<string, ServerProviderEntry[]>>, local: ServerProviderEntry[] | null = null) {
    this.fleetProviders = { local, byNode: { ...byNode } };
    if (local !== null) {
      for (const [subId, emitList] of this.providerSubEmitters) {
        this.providerSubs.get(subId)?.();
        this.providerSubs.delete(subId);
        emitList(local);
      }
    }
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  protected phoneId(prefix: string) { return (prefix + "a".repeat(26)).slice(0, 25) + "abcdefghijklmnopqrstuvwxyz234567"[++this.phoneSeq % 32]; }
  serveBotWork(botId: string, rows: ReadonlyArray<BotWorkRow>, advertise = true) {
    this.botWorkRows.set(botId, [...rows]);
    if (advertise && !this.botWatchdog) {
      this.botWatchdog = true;
      for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    }
    for (const sub of this.cardSubs) this.emit({ type: "bot_work_changed", subId: sub, botId, rows: [...rows] });
  }
  /** B-14: keep bots' tools (update_bot.tools), every skill-limit shape included. */
  serveBotTools() {
    this.botToolsServed = true;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** S2: the watchdog's notice on the bot's own thread about a worker quiet since lastActivityAt (user.notified notice,
   * source watchdog, stall), as goat2-host writes it. */
  notifyStall(botId: string, workerThreadId: string, lastActivityAt: string): string {
    const bot = this.world.bots.find((b) => b.botId === botId);
    const t = bot ? this.world.threads[bot.sessionThreadId] : undefined;
    const w = this.world.threads[workerThreadId];
    if (!t || !w) throw new Error("no such bot or worker");
    if (!w.card.activeRunId) this.touch(w, { activeRunId: "r-stalled" });
    const runId = w.card.activeRunId ?? "r-stalled";
    this.append(t, { type: "user.notified", runId: null, kind: "notice", source: "watchdog",
      text: '"' + w.card.title + '" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.',
      stall: { threadId: workerThreadId, runId, lastActivityAt } });
    this.touch(t, {});
    return runId;
  }
  startNewRun(workerThreadId: string): string {
    const w = this.world.threads[workerThreadId];
    if (!w) throw new Error("no such worker");
    const runId = "r-next-" + ++this.runSeq;
    this.touch(w, { status: "running", activeRunId: runId });
    return runId;
  }
  servePhones(opts: { readonly relay?: boolean } = {}) {
    this.phonesServed = true;
    this.phoneRelay = opts.relay !== false;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** A phone scanned the live QR: it waits for the person with its code. */
  scanPhoneInvite(name: string, platform: string, code: string) {
    if (this.phoneInvite === null) throw new Error("no live invite");
    const pairingId = this.phoneId("pair");
    const pairing = { inviteId: this.phoneInvite.inviteId, name, platform, code, expiresAt: this.phoneInvite.expiresAt };
    this.phonePairings.set(pairingId, pairing);
    for (const subId of this.phoneSubs) this.emit({ type: "phone_pairing", subId, pairingId, ...pairing });
  }
  /** Demo preset phone-scan: from now on this phone scans each new QR shortly after it is shown, as a person would. */
  scanPhoneInvitesAutomatically(phone: { readonly name: string; readonly platform: string; readonly code: string }) {
    this.phoneAutoScan = phone;
  }
  /** `goat2 connect invite` on this machine made a new invite: the live one ends as replaced (#5642), as goat2-host says. */
  replacePhoneInviteElsewhere() {
    const replaced = this.phoneInvite;
    this.phoneInvite = { inviteId: `demo-invite-${String(++this.phoneSeq).padStart(4, "0")}`, qr: "goat-pair-demo-cli", expiresAt: new Date(Date.now() + 600_000).toISOString() };
    if (replaced !== null) this.endPhoneInvite(replaced.inviteId, "replaced");
  }
  /** e2e: replace the served projects and push them to open subscribe_projects feeds, as goat2-host does on a change. */
  replaceProjects(projects: NonNullable<FakeWorld["projects"]>) {
    this.world.projects = projects;
    for (const subId of this.projectSubs) this.emit({ type: "projects", subId, projects: this.liveProjects() });
  }
  /** e2e: another machine's projects changed; its open feeds get the new list, as goat2-host's relay sends a change. */
  replaceRemoteProjects(nodeId: string, projects: NonNullable<FakeWorld["projects"]>) {
    this.world.remoteProjects = { ...this.world.remoteProjects, [nodeId]: projects };
    for (const [subId, node] of this.remoteProjectSubs) {
      if (node === nodeId) this.emit({ type: "projects", subId, projects: projects.filter((p) => p.deletedAt === null) });
    }
  }
  protected emitPhones() { for (const subId of this.phoneSubs) this.emit({ type: "phones", subId, phones: [...this.phoneList].sort((a, b) => a.id.localeCompare(b.id)) }); }
  protected endPairing(pairingId: string, outcome: "accepted" | "declined" | "expired") {
    this.phonePairings.delete(pairingId);
    for (const subId of this.phoneSubs) this.emit({ type: "phone_pairing_ended", subId, pairingId, outcome });
  }
  /** A paired phone checks this computer: its window shows six digits. */
  showMachineCheck(check: { readonly runId: string; readonly phoneName: string; readonly code: string; readonly expiresAt: number }) {
    this.machineCheck = check;
    for (const subId of this.phoneSubs) this.emit({ type: "machine_check_code", subId, ...check });
  }
  endMachineCheck() {
    const check = this.machineCheck;
    this.machineCheck = null;
    if (check !== null) for (const subId of this.phoneSubs) this.emit({ type: "machine_check_ended", subId, runId: check.runId });
  }
  serveVaultFence(status: VaultFenceHostStatus) {
    this.vaultFence = status;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  serveOnePassword(accounts: FakeOnePassword) {
    this.onePassword = accounts;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** The live invite stopped pairing (phone_invite_ended). */
  protected endPhoneInvite(inviteId: string, reason: "replaced" | "expired" | "cancelled" | "used" | "ended") {
    for (const subId of this.phoneSubs) this.emit({ type: "phone_invite_ended", subId, inviteId, reason });
  }
  enableMemoryScene(kind: MemorySceneKind = "memory"): FakeMemory {
    this.memory = new FakeMemory(kind, { emit: (f) => this.emit(f), now: this.opts.now });
    const status = this.memory.getStatus();
    this.settings = {
      ...this.settings,
      memoryEnabled: status.enabled,
      memorySyncEnabled: status.syncEnabled,
    };
    return this.memory;
  }
  enableDiskUsageScene() { this.setDiskUsageSceneLevel("elevated"); }
  /** E2E (ART-UX): the demo artifact store, to make a machine answer late or not at all. */
  get artifactsStore(): FakeArtifacts | null { return this.artifacts; }
  enableArtifacts(): FakeArtifacts {
    this.artifacts = new FakeArtifacts((frame) => this.emit(frame), () => Date.parse(this.opts.now()));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    return this.artifacts;
  }
  setDiskUsageSceneLevel(level: "ok" | "elevated" | "critical") {
    this.diskUsageSceneLevel = level;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Serve storage measurement (host_status.storageMeasure) with this answer to measure_storage. */
  serveStorageMeasurement(measurement: StorageMeasurement) {
    this.storageMeasurement = measurement;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Serve Compact storage (host_status.storageCompact) with this answer to compact_storage. */
  serveStorageCompaction(compaction: StorageCompaction) {
    this.storageCompaction = compaction;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  protected emitHostStatus(subId: string) {
    const since = this.opts.now();
    this.emit({ type: "host_status", subId,
      pressure: { level: "ok", since, reasons: [], loadPerCore: null, eventLoopDelayMs: null },
      disk: this.diskUsageSceneLevel !== null ? { level: this.diskUsageSceneLevel, since, availableBytes: 20_000_000_000, totalBytes: 100_000_000_000 } : { level: "ok", since, availableBytes: 0, totalBytes: 0 },
      admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
      botChatTabs: true,
      executionMachineDefaults: true,
      boardWs: true,
      boardWsV2: true,
      boardResolve: true,
      remoteBoard: true,
      ...(this.world.botHomeNodeId ? {
        remoteBots: true, remotePanels: true, remoteThreadCommands: true,
        poolMain: { nodeId: this.world.botHomeNodeId, botId: "main" },
        poolOwner: {
          v: 1 as const, phase: "ready" as const, clusterId: "demo", generation: "1", rosterRevision: "1",
          nodeId: this.world.botHomeNodeId,
          roster: Object.fromEntries(this.world.bots.map((b) => ["demo/" + b.botId, b.botId])),
        },
      } : {}),
      ...(this.botChannelsServed ? { botChannels: true, sidecars: true } : {}),
      ...(this.codexHooksState.served ? { codexHooks: true } : {}),
      ...(this.world.forgePullRequests
        ? {
            forge: true,
            ...(this.world.forgePullRequests.timelines || this.world.forgePullRequests.labels || this.world.forgePullRequests.assignees || this.world.forgePullRequests.viewedFiles || this.world.forgePullRequests.diffs || this.world.forgePullRequests.milestones || this.world.forgePullRequests.issues || this.world.forgePullRequests.issueComments
              ? {
                  pullRequestMethods: [
                    "pull_request_capabilities", "pull_request_workflow_runs", "pull_request_deployments", "pull_request_run_action",
                    ...(this.world.forgePullRequests.issues ? ["issue_get", "issue_write"] : []),
                    ...(this.world.forgePullRequests.timelines ? ["pull_request_timeline", "pull_request_update_comment"] : []),
                    ...(this.world.forgePullRequests.viewedFiles ? ["pull_request_viewed_files", "pull_request_set_file_viewed"] : []),
                    ...(this.world.forgePullRequests.viewedFiles || this.world.forgePullRequests.diffs ? ["pull_request_diff"] : []),
                    ...(this.world.forgePullRequests.viewedFiles ? ["pull_request_update", "pull_request_base_candidates"] : []),
                    ...(this.world.forgePullRequests.labels ? ["pull_request_label_candidates"] : []),
                    ...(this.world.forgePullRequests.assignees ? ["pull_request_assignee_candidates", "pull_request_set_assignees"] : []),
                    "pull_request_list_filters",
                    ...(this.world.forgePullRequests.issueComments ? ["issue_comments"] : []),
                    ...(this.world.forgePullRequests.issues ? ["issue_search"] : []),
                    ...(this.world.forgePullRequests.milestones ? ["pull_request_milestone_candidates", "pull_request_set_milestone"] : []),
                  ],
                }
              : {}),
          }
        : {}),
      ...(this.world.remoteSkills ? { remoteSkills: true, remoteSkillsMcp: true } : {}),
      ...(this.world.remoteProjects ? { remoteProjects: true, remotePanels: true } : {}),
      ...(this.remoteCheckpointsServed ? { remotePanels: true, remoteThreadCommands: true, remoteSideChatFork: true, remoteConversationBranching: true } : {}),
      ...(this.cleanupRunsServed ? { storageCleanupBackground: true } : {}),
      ...(this.phonesServed ? { phones: { max: 8 } } : {}),
      ...(this.machineIdentity !== null ? { machineIdentity: true } : {}),
      threadFind: true,
      ...(this.world.providers ? { multiAccountSettings: true } : {}),
      conversationBranching: true,
      ...(this.sshScene !== null ? { sshConnect: true } : {}),
      ...(this.tailnetPeers !== null ? { tailnetPeers: true } : {}),
      ...(this.codeJoinScene !== null ? { codeJoin: true } : {}),
      ...(this.machineInviteScene !== null ? { machineInvite: true } : {}),
      ...(this.codeJoinScene !== null && this.codeJoinScene.waiting.length > 0 ? { codeJoins: this.codeJoinScene.waiting.map((r) => ({ ...r })) } : {}),
      ...(this.poolOwner !== null ? { poolOwner: this.poolOwner } : {}),
      ...(this.accountJoinApprovals.length > 0 ? { accountJoinApprovals: this.accountJoinApprovals.map((r) => ({ ...r })) } : {}),
      ...(this.botWatchdog ? { botWorkLedger: true, botStallAlerts: true, ...(this.botStallStopServed ? { botStallStop: true } : {}) } : {}),
      ...(this.botToolsServed ? { botTools: true, botSkillsDenylist: true } : {}),
      ...(this.keepAwakeSupported ? { keepAwakeWhileAgentsWork: true } : {}),
      ...(this.computerUsePermissionsFixture !== null ? { computerUsePermissions: true } : {}),
      ...(this.keybindingsServed ? { keybindings: true } : {}),
      ...(this.storageMeasurement !== null ? { storageMeasure: true } : {}),
      ...(this.storageCompaction !== null ? { storageCompact: true } : {}),
      ...(this.computerUseAppsByThread !== null ? { computerUseApps: true } : {}),
      ...(this.desktopAppsListing !== null ? { desktopApps: true } : {}),
      ...(this.appearanceSyncSupported ? { appearanceSync: true, appearanceReview: true, ...(this.themeStudioSupported ? { themeStudio: true } : {}) } : {}),
      ...(this.managedSecrets !== null ? { secrets: true } : {}),
      ...(this.onePassword !== null ? { secretProviders: true } : {}),
      ...(this.vaultFence !== null ? { vaultFence: this.settings.vaultFenceEnabled ? this.vaultFence : { enforced: 0 } } : {}),
      ...(this.devImportStatus !== null ? { devImport: this.devImportStatus } : {}),
      ...(this.lanScene !== null ? { lanConnections: this.lanStatus(this.lanScene) } : {}),
      ...(this.fleetProviders !== null ? { remoteSettings: true, remoteProviderFlows: true, remoteProviderSetup: true } : {}),
      ...(this.artifacts !== null ? { artifacts: true, remoteArtifacts: true, artifactLibrary: true, remoteArtifactLibrary: true, artifactShares: true } : {}),
      ...(this.fleetUsageMachines !== null ? { fleetUsage: true } : {}),
      ...(this.cloudAgents !== null ? { cloudAgents: true } : {}),
      ...(this.projectServers !== null ? { projectServers: true } : {}),
      ...(this.routines !== null ? { remoteSettings: true, remoteBots: true, remoteRoutines: true } : {}),
      ...(this.externalJobs !== null ? { externalJobs: true, launchPages: true, crossMachineLaunchPages: true, descendantPages: true } : {}),
      ...(this.threadGroups !== null ? { threadGroups: true } : {}),
      ...(this.remoteUsageLedgers !== null ? { remoteUsageLedger: true } : {}),
      multiFolderThreads: true,
      quotedReply: true,
      remoteThreadContext: true } as HostFrame);
  }
  /** bindError: Pen's listener fails to open (a taken port) whenever the switch wants it on. holdListener: Pen has not
   * applied the switch yet (direct stays "off") until openLanListener(). directModes: a host after TS-1, which reports
   * the person's mode (lanConnections.mode) and takes update_settings({ directMode }); mode is that setting. */
  serveLanConnections(opts: { readonly relayOnly?: boolean; readonly relayless?: boolean; readonly setting?: boolean; readonly bindError?: string; readonly holdListener?: boolean; readonly directModes?: boolean; readonly mode?: DirectMode } = {}) {
    this.lanScene = { relayOnly: opts.relayOnly === true, relayless: opts.relayless === true, bindError: opts.bindError ?? null, holdListener: opts.holdListener === true, leases: new Set(), directModes: opts.directModes === true };
    if (opts.setting !== undefined) this.settings = { ...this.settings, lanConnections: opts.setting };
    if (opts.mode !== undefined) this.settings = { ...this.settings, directMode: opts.mode, lanConnections: opts.mode === "lan" };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Pen applies the switch (direct.set answered): its listener follows the setting and leases from now on. */
  openLanListener() {
    if (this.lanScene === null) return;
    this.lanScene.holdListener = false;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  protected lanStatus(scene: NonNullable<FakeHostState["lanScene"]>): LanConnectionsStatus & { readonly direct: string } {
    if (scene.directModes) return this.directModeStatus(scene);
    const setting = scene.relayOnly ? false : this.settings.lanConnections;
    const leased = !scene.relayOnly && scene.leases.size > 0;
    const wanted = !scene.relayOnly && (leased || setting !== false) && !scene.holdListener;
    return {
      enabled: !scene.relayOnly && (leased || (setting ?? true)),
      ...(setting !== undefined ? { setting } : {}),
      ...(leased ? { leased: true } : {}),
      ...(setting === true && scene.relayless ? { reason: "relayless" } : {}),
      ...(scene.relayOnly ? { relayOnly: true } : {}),
      direct: wanted ? (scene.bindError !== null ? "failed" : "192.0.2.10:47021") : "off",
      ...(wanted && scene.bindError !== null ? { directError: scene.bindError } : {}),
    };
  }
  /** host_status.lanConnections on a host after TS-1 (crates/goat2-host-kit/src/lan_switch.rs status): the person's
   * mode (HostSettings::direct_mode_setting), Pen's listener following the mode, or lan while an Add a machine lease is
   * live; tailnet listens on this machine's Tailscale address only. */
  private directModeStatus(scene: NonNullable<FakeHostState["lanScene"]>): LanConnectionsStatus & { readonly direct: string } {
    const stored = this.settings.directMode ?? (this.settings.lanConnections === undefined ? undefined : this.settings.lanConnections ? "lan" : "off");
    const mode: DirectMode | undefined = scene.relayOnly ? "off" : stored;
    const leased = !scene.relayOnly && scene.leases.size > 0;
    const desired: DirectMode | undefined = scene.relayOnly ? "off" : leased ? "lan" : mode;
    const wanted = desired !== undefined && desired !== "off" && !scene.holdListener;
    const address = desired === "tailnet" ? "100.64.0.10:47021" : "192.0.2.10:47021";
    return {
      enabled: desired !== undefined && desired !== "off",
      ...(mode !== undefined ? { setting: mode === "lan", mode } : {}),
      ...(leased ? { leased: true } : {}),
      ...((mode === "lan" || mode === "tailnet") && scene.relayless ? { reason: "relayless" } : {}),
      ...(scene.relayOnly ? { relayOnly: true } : {}),
      direct: wanted ? (scene.bindError !== null ? "failed" : address) : "off",
      ...(wanted && scene.bindError !== null ? { directError: scene.bindError } : {}),
    };
  }
  enableDevImportScene(status: DevImportStatus, report?: DevImportReport) {
    this.devImportStatus = { ...status };
    this.devImportReport = report ? { ...report } : null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  enableSecretsScene(entries: readonly ManagedSecretEntry[] = []) {
    this.managedSecrets = entries.map((e) => ({ ...e }));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  disableSecretsScene() {
    this.managedSecrets = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  setKeepAwakeSupported(supported: boolean) {
    this.keepAwakeSupported = supported;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  enableComputerUsePermissionsScene(permissions: ComputerUsePermissions) {
    this.computerUsePermissionsFixture = permissions;
    if (permissions.enabled !== undefined && this.settings.computerUseEnabled !== permissions.enabled) {
      this.settings = { ...this.settings, computerUseEnabled: permissions.enabled };
      for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
    }
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Merges additive CUA helper fields (`helperSource`, `helperPath`, `showInFinderPath`, `needsRestart`, `diagnosticReason`, `enabled`) into the active fixture. */
  updateComputerUsePermissionsScene(patch: Partial<ComputerUsePermissions>) {
    const base: ComputerUsePermissions = this.computerUsePermissionsFixture ?? {
      platform: "macos",
      state: "ready",
      accessibility: "granted",
      screenRecording: "granted",
      nextStep: null,
      panes: {
        accessibility: {
          url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
          name: "Accessibility",
        },
        screenRecording: {
          url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
          name: "Screen Recording",
        },
      },
      checkedAt: Date.now(),
      enabled: this.settings.computerUseEnabled ?? true,
    };
    this.enableComputerUsePermissionsScene({ ...base, ...patch });
  }
  setComputerUseEnabled(enabled: boolean) {
    this.settings = { ...this.settings, computerUseEnabled: enabled };
    if (this.computerUsePermissionsFixture !== null) {
      this.computerUsePermissionsFixture = { ...this.computerUsePermissionsFixture, enabled };
    }
    for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
  }
  disableComputerUsePermissionsScene() {
    this.computerUsePermissionsFixture = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  enableDesktopAppsScene(listing: DesktopAppsListing) {
    this.desktopAppsListing = listing;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  disableDesktopAppsScene() {
    this.desktopAppsListing = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  enableComputerUseAppsScene(byThread: Readonly<Record<string, readonly string[]>> = {}) {
    this.computerUseAppsByThread = new Map(
      Object.entries(byThread).map(([threadId, apps]) => [threadId, [...new Set(apps)].sort()]),
    );
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  disableComputerUseAppsScene() {
    this.computerUseAppsByThread = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  setComposerSkills(skills: ReadonlyArray<ComposerSkillEntry> | null) {
    this.composerSkillRoots = skills === null ? null : skills.map(composerSkillToWire);
  }
  enableComposerCatalogScene(
    skills: ReadonlyArray<ComposerSkillEntry> = DEFAULT_FAKE_COMPOSER_SKILLS,
    listing: DesktopAppsListing = DEFAULT_FAKE_DESKTOP_APPS,
  ) {
    this.setComposerSkills(skills);
    this.enableDesktopAppsScene(listing);
  }
  raiseIdentityAlerts() {
    this.fleetAlerts = true;
    this.broadcastFleet();
  }
  serveMachineIdentity(identity: MachineIdentity) {
    this.machineIdentity = { ...identity };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  setTailscale(tailscale: MachineIdentity["tailscale"]) {
    if (this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, tailscale };
  }
  serveTailnetPeers(list: TailnetPeerList) {
    const first = this.tailnetPeers === null;
    this.tailnetPeers = { tailscale: list.tailscale, peers: list.peers.map((peer) => ({ ...peer })) };
    if (first) for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  serveCodeJoin(scene: { code: string; nodeId: string; outcome: CodeJoinOutcome; waiting?: CodeJoinRequest[] }) {
    this.codeJoinScene = { ...scene, waiting: (scene.waiting ?? []).map((r) => ({ ...r })) };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  serveMachineInvite(scene: { invite?: MachineInvite; createError?: string; joinError?: string; joinedMachines?: number }) {
    this.machineInviteScene = { ...scene };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  setCodeJoinWaiting(waiting: CodeJoinRequest[]) {
    if (this.codeJoinScene === null) return;
    this.codeJoinScene = { ...this.codeJoinScene, waiting: waiting.map((r) => ({ ...r })) };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  serveAccountJoinApprovals(approvals: ReadonlyArray<AccountJoinApprovalRequest>) {
    this.accountJoinApprovals = approvals.map((r) => ({ ...r }));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Where the Hub really runs, or that it is on its way (phase "preparing"). */
  servePoolOwner(owner: PoolOwner) {
    this.poolOwner = owner;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  serveSshConnect(hosts: ReadonlyArray<SshHostEntry>, joins: Readonly<Record<string, MachineRef>>) {
    this.sshScene = { hosts: [...hosts], joins: { ...joins }, trusted: new Set() };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  protected sshConnect(frame: Extract<ClientFrame, { type: "ssh_connect" }>): Omit<CommandResult, "reqId"> {
    const scene = this.sshScene;
    if (scene === null) return this.fail("not_available", "Add a machine over SSH needs a real host.");
    const machine = scene.joins[frame.target];
    const alias = `goat2-${frame.target}`;
    if (machine === undefined) {
      return this.ok({ sshConnect: { target: frame.target, alias, outcome: "failed", step: "reachability", failure: "unreachable", message: `GOAT could not reach ${frame.target}.` } });
    }
    const token = `trust-${frame.target}`.padEnd(32, "0");
    if (!scene.trusted.has(frame.target) && frame.trustToken !== token) {
      return this.ok({ sshConnect: { target: frame.target, alias, outcome: "needs_trust", step: "host_key", hostKey: { fingerprint: "SHA256:demoDemoDemoDemoDemoDemoDemoDemoDemoDemoDem", algorithm: "ssh-ed25519" }, trustToken: token } });
    }
    scene.trusted.add(frame.target);
    if (!this.joinedMachines.some((m) => m.nodeId === machine.nodeId)) {
      this.joinedMachines.push(machine);
      if (this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, machines: this.machineIdentity.machines + 1 };
      this.broadcastFleet();
    }
    return this.ok({ sshConnect: { target: frame.target, alias, outcome: "connected", step: "done", machine } });
  }
  protected fleetSnapshot(): FleetSnapshot {
    const snapshot = this.fleetOverride ?? this.defaultFleetSnapshot();
    const nodeId = this.world.botHomeNodeId;
    return nodeId && !snapshot.home ? { ...snapshot, home: { nodeId, voterCount: 1 } } : snapshot;
  }

  private defaultFleetSnapshot(): FleetSnapshot {
    // This device as goat2-host serves it (lane R-E): online, its version, one HostSample.
    const since = this.opts.now();
    const local = { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" as const, version: "0.0.0+demo" },
      sample: { cpuPercent: 23, memoryUsedBytes: 9 * 2 ** 30, memoryTotalBytes: 16 * 2 ** 30, loadPerCore: 0.31,
        disk: { level: "ok" as const, since, availableBytes: 412 * 2 ** 30, totalBytes: 994 * 2 ** 30 }, maxThreads: null, heavySlots: 0,
        pressure: { level: "ok" as const, since, reasons: [], loadPerCore: 0.31, eventLoopDelayMs: null },
        admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null }, availability: "always_on" as const } };
    if (this.fleetRows !== null) {
      const total = 16 * 2 ** 30, disk = 1000 * 2 ** 30;
      return { machines: this.fleetRows.map((row, i) => ({
        status: { machine: { nodeId: i === 0 ? "demo-local" : `demo-row-${i}`, name: row.name }, state: "online" as const, version: "0.0.0+demo" },
        sample: { ...local.sample, loadPerCore: row.loadPerCore, memoryUsedBytes: Math.round(total * row.memoryShare), memoryTotalBytes: total,
          disk: { ...local.sample.disk, availableBytes: Math.round(disk * (1 - row.memoryShare)), totalBytes: disk },
          pressure: { ...local.sample.pressure, loadPerCore: row.loadPerCore } },
      })) };
    }
    if (!this.fleetAlerts) {
      const joined = this.joinedMachines.map((machine) => ({ status: { machine, state: "online" as const, path: "direct" as const, version: "0.0.0+demo" }, sample: local.sample }));
      return { machines: [local, ...joined] };
    }
    const mini = { nodeId: "5d1c2a64-3f0e-4c8e-9a52-1b2c3d4e5f60", name: "Mac mini" };
    const unknown = (penNodeId: string) => ({ nodeId: penNodeId, name: "Unknown machine" });
    return {
      machines: [local, { status: { machine: mini, state: "offline", version: "0.0.0+demo" } }],
      alerts: [
        { kind: "identity", tone: "destructive", machine: unknown("aaaaaaaaaaaaaaaaaaaaaaaaaa"), key: "aaaaaaaaaaaaaaaaaaaaaaaaaa:identity",
          label: "Unknown machine", detail: "Refused: this Pen node named a different device id before" },
        { kind: "identity", tone: "destructive", machine: unknown("bbbbbbbbbbbbbbbbbbbbbbbbbb"), key: "bbbbbbbbbbbbbbbbbbbbbbbbbb:identity",
          label: "Unknown machine", detail: "Refused: the device id it named is bound to another Pen node", holder: mini },
      ],
    };
  }
}

/** A force stop's answer and its audit line, as goat2-host returns them. */
function forceStopValue(threadId: string, stopped: boolean, now: string, reason: string | undefined, runId?: string): CommandValue {
  const status = stopped ? "stopped" : "already_stopped";
  return {
    forceStop: {
      threadId, status,
      audit: { auditId: "fs-demo-" + threadId, at: now, threadId, by: "person", status, hadRun: runId !== undefined, hadSession: stopped, ...(reason ? { reason } : {}), ...(stopped && runId ? { stoppedRunId: runId } : {}) },
    },
  };
}
