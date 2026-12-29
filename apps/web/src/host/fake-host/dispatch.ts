// FakeHost layer 7: send() (subscriptions and reads answered before the dedupe cache), command() (the dedupe
// cache), terminal opens and run(), whose prelude hands every command to the run*Commands layers.
import {
effectiveThreadCwd,
isWorktreeCardNotReady,
worktreeNotReadyReason,
} from "../threadCwd.ts";
import type { CommandError } from "@goat2/contracts-rs";
import { REPLAY_MAX_BYTES } from "@goat2/contracts-rs";
import type { AppearanceThemeAction, AppearanceThemeSnapshot, ClientAppearanceSettings, EnvironmentThemeRecord, MachineRef } from "@goat2/contracts-rs";
import { demoFolderExists, demoHostEntry, demoHostListing, demoProjectListing, demoProjectLogoUrl } from "../fakeWorkspace.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import { persistenceEnabled } from "@goat2/client/persistence";
import type { ClientFrame,CommandResult,CommandValue,HostFrame,LogLine } from "../wire.ts";
import { isArtifactFrame,isClientSettingsFrame,TUI_HOLDS,type FakeCommandFrame,type RunFrame } from "./types.ts";
import { fakeCheckpointAnswer } from "./branch.ts";
import { demoTurnCheckpoints,encodedBytes,fakeFreshTail,redactFrame } from "./helpers.ts";
import { fakeFoldSettledTurns } from "./fakeFold.ts";
import { FakeHostForgeCommands } from "./commands-forge.ts";
import { fakeScopedLedger, type FakeMachineLedger } from "./usageScope.ts";
import { runFakeCodexHooksOp } from "./codexHooks.ts";
import { FakeBoards } from "./boards.ts";

/** A demo listing with the folders New folder made in that folder (a folder that exists only that way lists too). */
function withCreatedFolders(
  listing: NonNullable<CommandValue["workspaceListing"]> | undefined,
  created: ReadonlySet<string> | undefined,
  directoryPath: string,
): NonNullable<CommandValue["workspaceListing"]> | undefined {
  if (created === undefined) return listing;
  const prefix = directoryPath === "" ? "" : directoryPath + "/";
  const children = [...created].filter((path) => path.startsWith(prefix) && !path.slice(prefix.length).includes("/"));
  if (listing === undefined && !created.has(directoryPath)) return undefined;
  const entries = [...(listing?.entries ?? [])];
  for (const path of children) {
    if (!entries.some((entry) => entry.path === path)) entries.push({ path, kind: "directory" });
  }
  entries.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return { entries, truncated: listing?.truncated ?? false };
}

export abstract class FakeHostDispatch extends FakeHostForgeCommands {
  private readonly boards = new Map<string | undefined, FakeBoards>();

  send(frame: ClientFrame) {
    if (this.state !== "open") return;
    // The test log never keeps secrets: auth responses and environment values are recorded redacted.
    this.received.push(redactFrame(frame));
    if (this.externalJobs?.take(frame)) return;
    if (this.routines?.take(frame)) return;
    if (frame.type === "subscribe_board" || frame.type === "unsubscribe_board" || frame.type === "board_action") {
      const node = frame.machine?.nodeId;
      const boards = this.boards.get(node) ?? new FakeBoards(this.opts.now);
      this.boards.set(node, boards);
      if (frame.type === "unsubscribe_board") {
        boards.unsubscribe(frame.boardId);
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
        return;
      }
      const result = frame.type === "subscribe_board" ? boards.subscribe(frame.boardId, frame.afterSeq, frame.epoch, frame.v2) : boards.action(frame.action);
      if ("error" in result) this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: result.error });
      else {
        const value = frame.type === "subscribe_board" ? { boardSubscription: result.value } : { boardAction: result.value };
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: value as CommandValue });
        const boardId = frame.type === "subscribe_board" ? frame.boardId : undefined;
        for (const update of result.updates) {
          const id = boardId ?? (update.type === "channels" ? update.boardId : update.type === "event" ? update.event.boardId : update.type === "plan" ? update.plan.boardId : update.type === "summary" ? update.summary.boardId : frame.type === "board_action" && "boardId" in frame.action ? frame.action.boardId : undefined);
          if (id && boards.watching(id)) this.emit({ type: "board_update", boardId: id, update, ...(frame.machine && { machine: frame.machine }) });
        }
      }
      return;
    }
    if (frame.type === "subscribe_preview_frames") {
      this.previewFrameSubs.set(frame.subId, {
        threadId: frame.threadId,
        ...(frame.bundleId !== undefined ? { bundleId: frame.bundleId } : {}),
        ...(frame.target !== undefined ? { target: frame.target } : {}),
      });
      return;
    }
    if (frame.type === "subscribe_usage") {
      if (this.usageRefused) {
        this.emit({ type: "error", subId: frame.subId, code: this.usageRefused.code, message: this.usageRefused.message });
      } else {
        this.usageSubs.add(frame.subId);
        this.emit({ type: "usage", subId: frame.subId, snapshot: this.getUsageLedgerSnapshot() });
      }
      return;
    }
    if (frame.type === "query_usage") {
      if (this.usageRefused) {
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: false,
          error: { code: "unavailable", reason: this.usageRefused.code, message: this.usageRefused.message, retryable: false },
        });
      } else {
        const snapshot = this.getUsageLedgerSnapshot();
        const scope = this.remoteUsageLedgers;
        if (scope !== null && (frame.machine !== undefined || frame.fleet === true)) {
          const named = (nodeId: string): MachineRef => ({ nodeId, name: nodeId });
          const machines: Array<readonly [MachineRef, FakeMachineLedger]> =
            frame.machine !== undefined
              ? [[frame.machine, frame.machine.nodeId === scope.local.nodeId ? snapshot : (scope.byNode[frame.machine.nodeId] ?? "unreachable")]]
              : [[scope.local, snapshot], ...Object.entries(scope.byNode).map(([nodeId, ledger]) => [named(nodeId), ledger] as const)];
          this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: fakeScopedLedger(this.opts.now(), machines) });
          return;
        }
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { usageLedger: snapshot },
        });
        if (frame.refresh === true) {
          for (const subId of this.usageSubs) {
            this.emit({ type: "usage", subId, snapshot });
          }
        }
      }
      return;
    }
    switch (frame.type) {
      case "subscribe_cards": {
        this.cardSubs.add(frame.subId);
        // As the real host (subscribe.rs): no cursor means every current card from the start, without cards_reset; a
        // cursor from another epoch gets cards_reset first.
        if (frame.after && frame.after.epoch !== this.world.epoch) this.emit({ type: "cards_reset", subId: frame.subId, reason: "epoch_changed", epoch: this.world.epoch });
        for (const b of this.world.bots) this.emit({ type: "bot_changed", subId: frame.subId, bot: b });
        if (this.proactiveStore.hasActivity(this.proactiveSettings())) {
          this.emit({
            type: "proactive_changed",
            subId: frame.subId,
            status: this.proactiveStore.statusSnapshot(this.proactiveSettings(), this.proactiveNowMs()),
          });
        }
        let max = 0;
        for (const t of Object.values(this.world.threads)) { if (this.externalJobs?.hides(t.card, frame.projectPage)) continue; max = Math.max(max, t.card.cardSeq); this.emit({ type: "card_changed", subId: frame.subId, card: t.card }); }
        // A host with external jobs answers card pages, so the client may ask for cards by id.
        if (this.externalJobs) this.emit({ type: "card_page", subId: frame.subId, pages: this.externalJobs.heldPages(frame.projectPage) });
        this.emit({ type: "cards_caught_up", subId: frame.subId, cursor: { epoch: this.world.epoch, cardSeq: max } });
        return;
      }
      case "subscribe_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) { this.emit({ type: "thread_reset", subId: frame.subId, threadId: frame.threadId, reason: "thread_missing", epoch: this.world.epoch }); return; }
        // A thread on another machine (ART-UX): the connected host relays its frames naming that machine (store.ts keys them).
        const relayed = frame.machine ? { machine: frame.machine } : {};
        this.threadSubs.set(frame.subId, frame.threadId);
        if (frame.machine) this.threadSubMachines.set(frame.subId, frame.machine);
        const last = t.lines.at(-1)?.seq ?? 0;
        const resetReason = frame.after && frame.after.epoch !== t.card.epoch ? "epoch_changed" as const : frame.after && frame.after.seq > last ? "invalid_cursor" as const : undefined;
        if (resetReason) this.emit({ type: "thread_reset", subId: frame.subId, threadId: frame.threadId, reason: resetReason, epoch: t.card.epoch });
        const fresh = frame.after == null || resetReason !== undefined;
        const after = fresh ? 0 : frame.after?.seq ?? 0;
        const compact = frame.compactWindow === true;
        const replay = fresh ? fakeFreshTail(t.lines, Math.max(1, frame.maxTurns ?? (compact ? 3 : 10)), Math.min(REPLAY_MAX_BYTES, Math.max(4096, frame.maxBytes ?? (compact ? 128 * 1024 : REPLAY_MAX_BYTES))), compact) : t.lines.filter((line) => line.seq > after);
        // As the real host (replay_fold.rs): a fresh replay asked to fold leaves out settled turns' work (fakeFold.ts).
        const folded = fresh && frame.foldSettledTurns === true ? fakeFoldSettledTurns(replay, t.card.kind === "bot") : null;
        for (const l of folded?.lines ?? replay) this.emit({ type: "thread_event", subId: frame.subId, threadId: frame.threadId, line: l, ...relayed } as HostFrame);
        const inherited = frame.includeInherited && fresh
          ? replay[0]?.seq === 1 ? this.inheritedHistory(frame.threadId) : t.card.forkedFrom ? { status: "pending" as const, segments: [] } : undefined
          : undefined;
        this.emit({ type: "thread_caught_up", subId: frame.subId, threadId: frame.threadId, cursor: { epoch: t.card.epoch, seq: last }, ...(inherited ? { inheritedHistory: inherited } : {}), ...(folded && folded.foldedTurns.length > 0 ? { foldedTurns: folded.foldedTurns } : {}), ...relayed } as HostFrame);
        for (const [tabId, owner] of this.browserOwners.get(frame.threadId) ?? []) this.emit({ type: "browser_tab_owner", subId: frame.subId, threadId: frame.threadId, tabId, ...owner });
        this.emit({ type: "browser_tab_owners_caught_up", subId: frame.subId, threadId: frame.threadId, ownerEpoch: this.browserOwnerEpoch });
        if (t.liveWork) this.emit({ type: "thread_live_work", subId: frame.subId, threadId: frame.threadId, work: t.liveWork });
        for (const r of t.running ?? []) {
          const subId = frame.subId;
          this.emit({ type: "item_started", subId, threadId: frame.threadId, item: r.item });
          if (r.output) this.emit({ type: "text_append", subId, threadId: frame.threadId, itemId: r.item.id, offset: 0, text: r.output, streamKind: "command_output" });
          const later = r.later;
          if (later) setTimeout(() => this.emit({ type: "text_append", subId, threadId: frame.threadId, itemId: r.item.id, offset: r.output.length, text: later, streamKind: "command_output" }), 1500);
        }
        return;
      }
      case "unsubscribe":
        this.dropSubscription(frame.subId);
        return;
      // The demo host has no inbox items; settings are served from memory. It writes no bot attention events, so it
      // refuses that feed as a host without it does (ws/mod.rs not_available): its bots alert from their cards.
      case "subscribe_inbox":
        this.emit({ type: "inbox", subId: frame.subId, items: [] });
        return;
      case "subscribe_attention":
        this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "the demo host writes no bot attention events" });
        return;
      case "subscribe_settings":
        this.settingsSubs.add(frame.subId);
        this.emit({ type: "settings", subId: frame.subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return;
      case "subscribe_host_status": {
        this.hostStatusSubs.add(frame.subId);
        if (!this.hostStatusHeld) this.emitHostStatus(frame.subId);
        return;
      }
      case "subscribe_fleet": {
        this.fleetSubs.add(frame.subId);
        this.emit({ type: "fleet", subId: frame.subId, snapshot: this.fleetSnapshot() });
        return;
      }
      case "subscribe_fleet_summary": {
        this.fleetSummarySubs.set(frame.subId, 1);
        this.emitFleetSummary(frame.subId, this.fleetSnapshot());
        return;
      }
      case "subscribe_fleet_usage": {
        if (this.fleetUsageMachines === null) {
          this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "the fleet usage feed is off" });
          return;
        }
        this.fleetUsageSubs.add(frame.subId);
        this.emit({ type: "fleet_usage", subId: frame.subId, seq: 1, machines: this.fleetUsageMachines });
        return;
      }
      case "subscribe_thread_groups": {
        const groups = this.currentThreadGroups();
        if (groups === null) {
          this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "this host keeps no thread groups" });
          return;
        }
        this.threadGroupSubs.add(frame.subId);
        this.emit({ type: "thread_groups", subId: frame.subId, groups });
        return;
      }
      case "subscribe_project_clones":
        this.projectCloneSubs.add(frame.subId);
        this.emit({ type: "project_clones", subId: frame.subId, clones: this.projectClones });
        return;
      case "subscribe_projects":
        if (frame.machine) {
          const remote = this.world.remoteProjects?.[frame.machine.nodeId];
          if (!remote) {
            const label = frame.machine.name.trim() || frame.machine.nodeId;
            this.emit({ type: "error", subId: frame.subId, code: "remote_outdated", message: label + " runs an older GOAT 2 that cannot show its projects on another machine; update it from Fleet" });
            return;
          }
          this.remoteProjectSubs.set(frame.subId, frame.machine.nodeId);
          this.emit({ type: "projects", subId: frame.subId, projects: remote.filter((p) => p.deletedAt === null) });
          return;
        }
        if (this.world.projectsRefused !== undefined) {
          this.emit({ type: "error", subId: frame.subId, code: "not_available", message: this.world.projectsRefused });
          return;
        }
        this.projectSubs.add(frame.subId);
        this.emit({ type: "projects", subId: frame.subId, projects: this.liveProjects() });
        return;
      case "read_page": {
        const t = this.world.threads[frame.threadId];
        if (!t) { this.emit({ type: "error", reqId: frame.reqId, code: "store_error", message: "thread not found" }); return; }
        if (frame.limit < 1 || frame.limit > 500 || (frame.inheritedCursor && !frame.includeInherited)) {
          this.emit({ type: "error", reqId: frame.reqId, code: "bad_frame", message: "Invalid history page request." });
          return;
        }
        const older = frame.inheritedCursor ? [] : t.lines.filter((l) => l.seq < frame.before);
        const page: LogLine[] = [];
        let pageBytes = 0;
        for (const entry of [...older].reverse()) {
          const size = encodedBytes(entry) + 1;
          if (page.length >= frame.limit || (page.length > 0 && pageBytes + size > REPLAY_MAX_BYTES)) break;
          page.unshift(entry);
          pageBytes += size;
        }
        const hasMore = older.length > page.length;
        try {
          const inherited = frame.includeInherited
            ? hasMore ? t.card.forkedFrom ? { status: "pending" as const, segments: [] } : undefined
              : this.inheritedHistory(frame.threadId, frame.inheritedCursor, frame.limit, Math.max(0, REPLAY_MAX_BYTES - encodedBytes(page) - 2048))
            : undefined;
          this.emit({ type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: page, hasMore, ...(inherited ? { inheritedHistory: inherited } : {}) });
        } catch {
          this.emit({ type: "error", reqId: frame.reqId, code: "store_error", message: "invalid inherited cursor" });
        }
        return;
      }
      case "find_in_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) { this.emit({ type: "error", reqId: frame.reqId, code: "store_error", message: "thread not found" }); return; }
        const query = frame.query.trim().toLowerCase();
        if (!query || frame.query.length > 200) {
          this.emit({ type: "error", reqId: frame.reqId, code: "bad_frame", message: "Invalid find_in_thread query." });
          return;
        }
        const matches: Array<{ entryId: string; runId?: string; occurrence: number; seq: number }> = [];
        for (const l of t.lines) {
          if (l.type !== "item.completed") continue;
          const item = l.item;
          let entryId: string | null = null;
          let text = "";
          if ((item.type === "assistant_message" || item.type === "user_message") && "messageId" in item && "text" in item && typeof item.messageId === "string" && typeof item.text === "string") {
            entryId = item.messageId;
            text = item.text;
          } else if (item.type === "proposed_plan" && "markdown" in item && typeof item.markdown === "string") {
            entryId = item.id;
            text = item.markdown;
          }
          if (!entryId) continue;
          const hay = text.toLowerCase();
          let cursor = 0;
          let occurrence = 0;
          while (cursor <= hay.length - query.length) {
            const idx = hay.indexOf(query, cursor);
            if (idx === -1) break;
            matches.push({ entryId, runId: l.runId, occurrence, seq: l.seq });
            occurrence += 1;
            cursor = idx + query.length;
          }
        }
        const scannedThroughSeq = t.lines.at(-1)?.seq ?? 0;
        this.emit({
          type: "thread_find_matches",
          reqId: frame.reqId,
          threadId: frame.threadId,
          matches,
          total: matches.length,
          scannedThroughSeq,
        });
        return;
      }
      // The demo host has no git folders: the Changes tab shows its "not a git repository" state. The remote-checkpoints
      // scene answers a turn list instead: one checkpoint per finished run of the thread.
      case "vcs_diff": {
        const checkpointed = this.remoteCheckpointsServed && frame.scope === "turn" ? this.world.threads[frame.threadId] : undefined;
        if (checkpointed) {
          this.emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, diff: demoTurnCheckpoints(checkpointed.lines, frame.runId) });
          return;
        }
        this.emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, diff: {
          scope: frame.scope, state: "not_repository", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [],
          message: "The demo host has no git folders." } });
        return;
      }
      case "checkpoint_restore":
      case "checkpoint_redo":
        if (!this.remoteCheckpointsServed) this.emit({ type: "error", reqId: frame.reqId, code: "not_available", message: "The demo host has no git folders." });
        else this.emit({ type: frame.type, reqId: frame.reqId, threadId: frame.threadId, answer: fakeCheckpointAnswer(frame) });
        return;
      case "vcs_patch":
      case "vcs_diff_file_contents":
        this.emit({ type: "error", reqId: frame.reqId, code: "not_repository", message: "The demo host has no git folders." });
        return;
      case "subscribe_providers": {
        // Provider scenes serve fakeProviders.ts; a world without one has no provider instances (empty state).
        const subId = frame.subId;
        if (frame.machine !== undefined && frame.machine !== null && this.fleetProviders !== null) {
          this.emit({ type: "providers", subId, providers: this.fleetProviders.byNode[frame.machine.nodeId] ?? [] });
          return;
        }
        const emitList = (providers: ServerProviderEntry[]) => {
          this.lastProviders = providers;
          this.emit({ type: "providers", subId, providers: providers.filter((e) => !this.deletedProviders.has(e.instanceId)) });
        };
        this.providerSubEmitters.set(subId, emitList);
        if (this.fleetProviders?.local) emitList(this.fleetProviders.local);
        else if (this.world.providers) this.providerSubs.set(subId, this.world.providers.onList(emitList));
        else emitList([]);
        return;
      }
      case "subscribe_terminal":
        this.terminals.subscribe(frame);
        return;
      case "subscribe_workspace": {
        // The demo tree changes only by New folder, so a watch only confirms which folders exist.
        const created = this.createdWorkspaceFolders.get(frame.cwd);
        const exists = (d: string) => demoFolderExists(d) || created?.has(d) === true;
        const directories = frame.directories.filter(exists);
        const failed = frame.directories.filter((d) => !exists(d));
        this.emit({ type: "workspace_watching", subId: frame.subId, directories, ...(failed.length > 0 ? { failed } : {}) });
        return;
      }
      case "terminal_resize":
      case "terminal_input":
        this.terminals.input(frame);
        return;
      case "subscribe_storage_cleanup":
        if (this.cleanupServed) {
          this.cleanupSubs.add(frame.subId);
          this.emitCleanup(frame.subId);
          return;
        }
        this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "storage cleanup is not available on this host yet" });
        return;
      case "subscribe_phones":
        if (!this.phonesServed) {
          // the real host answers the same until it serves phones (R-D; host_status.phones says when it does)
          this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Phones are not available in this demo." });
          return;
        }
        // R-D: the whole list, then every pairing still waiting.
        this.phoneSubs.add(frame.subId);
        this.emit({ type: "phones", subId: frame.subId, phones: [...this.phoneList] });
        for (const [pairingId, pairing] of this.phonePairings) this.emit({ type: "phone_pairing", subId: frame.subId, pairingId, ...pairing });
        if (this.machineCheck !== null) this.emit({ type: "machine_check_code", subId: frame.subId, ...this.machineCheck });
        return;
      case "subscribe_pull_request":
      case "subscribe_pull_request_refreshes":
        // As the host: a refused subscription still ends the stream its reused subId named.
        this.dropSubscription(frame.subId);
        this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Pull request subscriptions are not available in this demo." });
        return;
      case "resync_item":
      case "pong":
        return;
      // The desktop tab relay (P3-S) is Electron main's connection, never the renderer's.
      case "desktop_screen_attach":
      case "screen_tab_reply":
      case "permission_guide_reply":
      case "screen_tab_event":
        return;
      case "subscribe_artifacts":
        if (this.artifacts) this.artifacts.subscribe(frame.subId, frame.machine ?? null);
        else this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Artifacts are not turned on on this machine" });
        return;
      case "subscribe_memory":
        if (this.memory) this.memory.subscribe(frame.subId);
        else this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "memory is not available on this host" });
        return;
      case "live_view_input":
        this.emit({ ...this.fail("not_available", "Live view control is not available in this demo."), reqId: frame.reqId });
        return;
      default:
        if ("reqId" in frame && "clientRequestId" in frame) this.command(frame);
    }
  }

  // ------------------------------------------------------------ commands
  protected command(frame: FakeCommandFrame) {
    // GOAT Artifacts P1-D: answered before the dedupe cache like the host (reads are never cached; writes replay from
    // the store's own request ledger).
    if (isArtifactFrame(frame)) {
      const raw = frame as unknown as { readonly type: string; readonly clientRequestId?: string; readonly machine?: MachineRef; readonly shell?: { readonly origin?: string } } & Record<string, unknown>;
      const answered = this.artifacts?.command(raw, raw.shell?.origin ?? "") ?? null;
      const reply = (answer: Awaited<NonNullable<typeof answered>> | null) => {
        if (answer === null) {
          this.emit({ ...this.unavailable("not_available", "unavailable", "Artifacts are not available in the demo host."), reqId: frame.reqId });
        } else if (answer.ok) {
          this.emit({ ...this.ok(answer.value as CommandValue), reqId: frame.reqId } as CommandResult);
        } else {
          this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: answer.code as CommandError["code"], reason: answer.reason, message: answer.message, retryable: false } } as CommandResult);
        }
      };
      if (answered instanceof Promise) void answered.then(reply);
      else reply(answered);
      return;
    }
    if (frame.type === "terminal_open") {
      this.openTerminal(frame);
      return;
    }
    if (frame.type === "measure_storage") {
      if (this.storageMeasurement !== null) this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageMeasurement: this.storageMeasurement } });
      else this.emit({ ...this.fail("not_available", "Storage measurement is not available in the demo host."), reqId: frame.reqId });
      return;
    }
    if (frame.type === "compact_storage") {
      if (this.storageCompaction !== null) this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageCompaction: this.storageCompaction } });
      else this.emit({ ...this.fail("not_available", "Compact storage is not available in the demo host."), reqId: frame.reqId });
      return;
    }
    // list_refs is a read like the real host's: answered afresh, never kept in the dedupe cache.
    // Bot API reads and key issuance bypass the dedupe cache, as on the host. In particular the
    // one-time plaintext key is never retained in the fake host's command results.
    if (frame.type === "bot_api") {
      this.emit({ ...this.run(frame), reqId: frame.reqId });
      return;
    }
    if (frame.type === "terminal_list" || frame.type === "terminal_close" || frame.type === "terminal_clear"
      || frame.type === "list_refs") {
      this.emit({ ...this.run(frame), reqId: frame.reqId });
      return;
    }
    const servers = this.projectServers?.answer(frame);
    if (servers) {
      this.emit({ ...servers, reqId: frame.reqId } as CommandResult);
      return;
    }
    const cloud = this.cloudAgents?.answer(frame);
    if (cloud) {
      const send = () => this.emit({ ...cloud, reqId: frame.reqId } as CommandResult);
      if (!this.cloudAgents?.holds(frame.type, send)) send();
      return;
    }
    // Host files outside every workspace (scene "bot-file-links"): absolute paths read, list and download as the real
    // host serves a thread-referenced folder.
    const hostFiles = this.world.hostFiles;
    const hostRoot = hostFiles && frame.type === "workspace_list_entries" && demoHostEntry(hostFiles, frame.cwd)?.kind === "directory";
    if (hostFiles && frame.type === "workspace_list_entries" && (frame.directoryPath.startsWith("/") || hostRoot)) {
      const listing = frame.directoryPath.startsWith("/")
        ? demoHostListing(hostFiles, frame.directoryPath)
        : demoHostListing(hostFiles, frame.cwd.replace(/\/+$/u, "") + (frame.directoryPath ? "/" + frame.directoryPath : ""), frame.cwd);
      this.emit({
        ...(listing ? this.ok({ workspaceListing: listing }) : this.unavailable("directory_list_failed", "not_found", "No such folder.")),
        reqId: frame.reqId,
      } as CommandResult);
      return;
    }
    if (hostFiles && (frame.type === "workspace_read_file" || frame.type === "workspace_asset_url") && frame.relativePath.startsWith("/")) {
      const entry = demoHostEntry(hostFiles, frame.relativePath);
      const refuse = (reason: string, message: string) =>
        this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason, message, retryable: false } } as CommandResult);
      if (entry === undefined) refuse("deleted_on_disk", "The file is not on disk.");
      else if (frame.type === "workspace_asset_url") {
        if (entry.kind === "binary") {
          this.emit({ ...this.ok({ assetUrl: { relativeUrl: "/api/assets/demo-host-file/" + encodeURIComponent(frame.relativePath.split("/").at(-1) ?? "file"), expiresAt: Date.now() + 3_600_000 } }), reqId: frame.reqId } as CommandResult);
        } else refuse("workspace_path_outside_root", "Not a download.");
      } else if (entry.kind === "directory") refuse("path_not_file", "The path is a folder.");
      else if (!("contents" in entry)) refuse("binary_file", "The file is not text.");
      else {
        const bytes = new TextEncoder().encode(entry.contents).length;
        this.emit({ ...this.ok({ workspaceFile: { relativePath: frame.relativePath, contents: entry.contents, byteLength: bytes, truncated: false, version: "v1" } }), reqId: frame.reqId } as CommandResult);
      }
      return;
    }
    if (frame.type === "workspace_list_entries") {
      const dirPath = frame.directoryPath.replace(/\/+$/u, "");
      const isHostDir = dirPath.startsWith("/") || dirPath === "~" || dirPath.startsWith("~/");
      const matchedProject = isHostDir
        ? this.liveProjects().find((project) => {
            const root = project.workspaceRoot.replace(/\/+$/u, "");
            return dirPath === root || dirPath.startsWith(root + "/");
          })
        : undefined;
      if (matchedProject) {
        const root = matchedProject.workspaceRoot.replace(/\/+$/u, "");
        const sub = dirPath === root ? "" : dirPath.slice(root.length + 1);
        const base = demoProjectListing(root, sub);
        const listing = base
          ? {
              ...base,
              entries: base.entries.map((entry) => ({
                ...entry,
                path: `${root}/${entry.path}`,
              })),
            }
          : undefined;
        this.emit({
          ...(listing ? this.ok({ workspaceListing: listing }) : this.unavailable("directory_list_failed", "not_found", "No such folder in the demo workspace.")),
          reqId: frame.reqId,
        } as CommandResult);
        return;
      }
      const listing = withCreatedFolders(
        demoProjectListing(frame.cwd, frame.directoryPath),
        this.createdWorkspaceFolders.get(frame.cwd),
        frame.directoryPath,
      );
      this.emit({
        ...(listing ? this.ok({ workspaceListing: listing }) : this.unavailable("directory_list_failed", "not_found", "No such folder in the demo workspace.")),
        reqId: frame.reqId,
      } as CommandResult);
      return;
    }
    // File reads and saves (P3-F slice 3): the demo host has no file contents yet; refused before
    // the dedupe cache so it never keeps a path or a file's contents.
    // A demo repository's own logo (GOAT 2 project logo): minted like the host's workspace_asset_url, every other
    // file stays refused below.
    const demoLogo = frame.type === "workspace_asset_url" ? demoProjectLogoUrl(frame.cwd, frame.relativePath) : null;
    if (demoLogo !== null) {
      this.emit({ ...this.ok({ assetUrl: { relativeUrl: demoLogo, expiresAt: Date.now() + 3_600_000 } }), reqId: frame.reqId } as CommandResult);
      return;
    }
    if (frame.type === "workspace_read_file" || frame.type === "workspace_write_file" || frame.type === "workspace_asset_url") {
      this.emit({ ...this.fail("not_available", "Files cannot be opened in the demo host yet."), reqId: frame.reqId });
      return;
    }
    // The tree's git colours (P3-F): the demo workspace is not a git work tree, so nothing changed. A read,
    // answered before the dedupe cache as the host does.
    if (frame.type === "workspace_git_status") {
      this.emit({ ...this.ok({ workspaceGitStatus: { entries: [], truncated: false } }), reqId: frame.reqId } as CommandResult);
      return;
    }
    const rawFrame = frame as unknown as Record<string, unknown>;
    if (isClientSettingsFrame(frame)) {
      if (rawFrame["type"] === "client_settings_update") {
        const patch = rawFrame["patch"] as Record<string, unknown>;
        if (typeof patch["onboardingStartedAt"] === "string") this.clientSettings.onboardingStartedAt = patch["onboardingStartedAt"];
        if (typeof patch["onboardingCompletedAt"] === "string") this.clientSettings.onboardingCompletedAt = patch["onboardingCompletedAt"];
        if (patch["defaultModelSelection"] === null) delete this.clientSettings.defaultModelSelection;
        else if (patch["defaultModelSelection"] !== undefined) this.clientSettings.defaultModelSelection = patch["defaultModelSelection"] as import("../../providers/defaultSelection.ts").Selection;
      }
      this.emit({ type: "command_result", reqId: rawFrame["reqId"] as string, ok: true, value: { ...this.clientSettings } as unknown as CommandValue });
      return;
    }
    if (frame.type === "read_appearance") {
      this.emit({
        type: "command_result",
        reqId: frame.reqId,
        ok: true,
        value: { appearance: this.appearance } as unknown as CommandValue,
      });
      return;
    }
    if (frame.type === "update_appearance") {
      const gate = this.appearanceUpdateGate;
      if (gate) void gate.then(() => this.updateAppearance(frame));
      else this.updateAppearance(frame);
      return;
    }
    if (frame.type === "codex_hooks") {
      const outcome = runFakeCodexHooksOp(this.codexHooksState, frame.request);
      if (!outcome.ok) {
        this.emit({ ...this.fail(outcome.code, outcome.message), reqId: frame.reqId });
      } else {
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { codexHooks: outcome.result },
        });
      }
      return;
    }
    if (rawFrame["type"] === "fleet_update_check" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.check(rawFrame, this.opts.now());
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    if (rawFrame["type"] === "fleet_update_apply" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.apply(rawFrame);
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    if (rawFrame["type"] === "opencodex_sync" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.syncOpenCodex(rawFrame);
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    if (rawFrame["type"] === "ssh_host_prepare" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.prepareSshHost(rawFrame);
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    // Proactive actions: reads and write-only token updates never store raw args in the dedupe cache.
    if (frame.type === "proactive_action" && (
      frame.action.action === "get_status" ||
      frame.action.action === "list_briefings" ||
      frame.action.action === "list_audit" ||
      frame.action.action === "prepare_draft_send" ||
      frame.action.action === "update_discord_token"
    )) {
      this.emit({ ...this.run(frame), reqId: frame.reqId });
      return;
    }
    // Commands that carry secrets or paths are refused before the dedupe cache, so the cache never
    // keeps their arguments (and a reused request id gets the refusal, not a conflict). A set_provider_instance
    // without config or environment carries only id, driver, name and agent, and Claude's auto-compact window is a
    // plain number the real host lists too: the provider scenes serve both.
    const carriesValues = frame.type === "set_provider_instance"
      && (Object.keys(frame.config ?? {}).some((key) => key !== "autoCompactWindow") || (frame.environment ?? []).length > 0);
    if (frame.type === "provider_auth_respond" || frame.type === "answer_secret_request" || frame.type === "answer_secret_envelope" || carriesValues) {
      this.emit({ ...this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`), reqId: frame.reqId } as CommandResult);
      return;
    }
    // The sidecar upsert carries a write-only bearer token. Answer it without the dedupe cache so the token is not kept.
    if (frame.type === "bot_channel" && frame.request.op === "upsert_sidecar_slot") {
      this.emit({ ...this.run(frame), reqId: frame.reqId });
      return;
    }
    const { reqId, clientRequestId, ...args } = frame;
    const key = JSON.stringify(args);
    const seen = this.results.get(clientRequestId);
    if (seen && (seen.args !== key || !seen.rerun)) {
      if (seen.args !== key) {
        this.emit({ type: "command_result", reqId, ok: false, error: { code: "conflict", reason: "idempotency_conflict", message: "This request id was already used for a different command.", retryable: false } });
      } else {
        this.emit({ ...seen.result, reqId, ...(seen.result.value ? { value: { ...seen.result.value, deduped: true } } : {}) } as CommandResult);
      }
      return;
    }
    // A take over is state-free and repeatable, like the real host: its key is reserved with its
    // arguments (another command reusing it conflicts) but every call is answered afresh. stop_agents
    // likewise (ClientFrame StopAgents): a retry runs again and reports the current state.
    // get_thread_workspace_status is a read reserved the same way (C5-37 review P1), and search_threads (P5-S),
    // locate_thread and workspace search (P3-F). offload_thread answers with the move's phase each time,
    // delete_finished_threads with what became of each thread.
    if (frame.type === "handoff_take_over" || frame.type === "offload_thread" || frame.type === "delete_finished_threads" || frame.type === "stop_agents" || frame.type === "get_thread_workspace_status" || frame.type === "computer_use_permissions" || frame.type === "list_computer_use_apps" || frame.type === "list_desktop_apps" || frame.type === "native_app_icon_url" || frame.type === "surface_icon_url" || frame.type === "list_worktrees" || frame.type === "search_threads"
      || frame.type === "locate_thread" || frame.type === "workspace_search_entries" || frame.type === "workspace_search_contents") {
      const result = this.run(frame);
      if (!seen) this.results.set(clientRequestId, { args: key, result, rerun: true });
      this.emit({ ...result, reqId } as CommandResult);
      return;
    }
    const result = this.run(frame);
    // Like goat2-host (core/commands.rs dedupe, e2a1add82a9): a refusal for a passing condition that applied
    // nothing (the session's terminal UI holding the thread) keeps the request id reserved for these arguments
    // but reruns on a retry with the same id, so Resend works once the terminal UI closes.
    const passing = !result.ok && (result.error?.message === TUI_HOLDS || (result.error?.reason === "not_available" && (frame.type === "run_storage_cleanup" || frame.type === "respond_worktree_cleanup_preview" || frame.type === "restore_thread_workspace" || frame.type === "remove_worktree")));
    this.results.set(clientRequestId, { args: key, result, ...(passing ? { rerun: true } : {}) });
    this.emit({ ...result, reqId } as CommandResult);
  }

  protected openTerminal(frame: Extract<ClientFrame, { type: "terminal_open" }>) {
    const { reqId, clientRequestId, threadId, cols, rows, shell } = frame;
    const thread = this.world.threads[threadId];
    if (!clientRequestId || !cols || !rows) {
      const message = clientRequestId ? "cols and rows must be at least 1" : "clientRequestId is empty";
      this.emit({ ...this.fail("invalid_request", message), reqId });
      return;
    }
    if (!thread) {
      this.emit({ ...this.fail("thread_not_found", "No such thread."), reqId });
      return;
    }
    const resolvedCwd = effectiveThreadCwd(thread.card);
    if (!resolvedCwd) {
      const reason = worktreeNotReadyReason(thread.card);
      this.emit({
        ...this.fail(
          isWorktreeCardNotReady(thread.card) ? "not_available" : "invalid_request",
          reason ?? "Thread has no working directory.",
        ),
        reqId,
      });
      return;
    }
    const cwd = frame.cwd ?? resolvedCwd;
    const args = JSON.stringify([threadId, cwd, shell ?? [], cols, rows]);
    const seen = this.terminalOpens.get(clientRequestId);
    if (seen) {
      if (seen.args === args) this.emit({ ...this.ok({ ...seen.result.value, deduped: true }), reqId });
      else this.emit({ type: "command_result", reqId, ok: false, error: {
        code: "conflict", reason: "idempotency_conflict",
        message: "This request id was already used for a different terminal open.", retryable: false,
      } });
      return;
    }
    if (this.terminalOpens.size >= 256) {
      const oldest = this.terminalOpens.keys().next();
      if (!oldest.done) this.terminalOpens.delete(oldest.value);
    }
    const result = this.ok({ threadId, terminal: this.terminals.open(frame, cwd) });
    this.terminalOpens.set(clientRequestId, { args, result });
    this.emit({ ...result, reqId });
  }


  protected run(frame: RunFrame): Omit<CommandResult, "reqId"> {
    const now = this.opts.now();
    const demo = this.world.forgePullRequests;
    const raw = frame as unknown as { type: string; pullRequest?: { number: number }; input?: { query?: string; assignees?: string[]; assigned?: boolean; milestone?: number | null } };
    if (demo?.assignees || demo?.milestones) {
      if (raw.type === "forge_providers") return this.ok({ forgeProviders: [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "", detail: null, auth: { status: "authenticated", host: demo.host, account: "jun", detail: null } }] });
      const milestones = demo.milestones?.[raw.pullRequest?.number ?? -1];
      if (raw.type === "pull_request_milestone_candidates" && milestones) {
        const query = raw.input?.query?.toLowerCase() ?? "";
        return this.ok({ pullRequestMilestoneCandidates: { ...milestones, candidates: milestones.candidates.filter((item) => `${item.title} ${item.description ?? ""}`.toLowerCase().includes(query)) } } as unknown as CommandValue);
      }
      if (raw.type === "pull_request_set_milestone" && milestones && raw.input?.milestone !== undefined) {
        const selected = milestones.candidates.find((item) => item.number === raw.input?.milestone) ?? null;
        for (const item of milestones.candidates) item.isCurrent = item.number === selected?.number;
        const detail = demo.details?.[raw.pullRequest?.number ?? -1];
        if (detail) Object.assign(detail, { milestone: { current: selected ? { number: selected.number, title: selected.title, description: selected.description, dueOn: selected.dueOn } : null } });
        return this.ok();
      }
      const candidates = demo.assignees?.[raw.pullRequest?.number ?? -1];
      if (raw.type === "pull_request_assignee_candidates" && candidates) {
        const query = raw.input?.query?.toLowerCase() ?? "";
        return this.ok({ pullRequestAssigneeCandidates: { candidates: candidates.filter((person) => `${person.login} ${person.name ?? ""}`.toLowerCase().includes(query)), truncated: false } } as unknown as CommandValue);
      }
      if (raw.type === "pull_request_set_assignees" && candidates && raw.input?.assignees && typeof raw.input.assigned === "boolean") {
        for (const person of candidates) if (raw.input.assignees.includes(person.login) && raw.input.assigned !== undefined) person.isAssigned = raw.input.assigned;
        return this.ok();
      }
    }
    if ((frame.type === "start_thread" || frame.type === "change_thread") && frame.modelSelection &&
        persistenceEnabled(frame.modelSelection) && !this.supportsPersistenceMode(frame.modelSelection)) {
      return this.fail("not_allowed", "This model does not support persistence.");
    }
    if ((frame.type === "start_thread" || frame.type === "change_thread") && frame.interactionMode === "plan" && !this.opts.planModeEnabled) {
      return this.fail("not_allowed", "Plan mode is not enabled");
    }
    if (frame.type === "start_thread" && frame.machine && frame.interactionMode !== undefined) {
      return this.fail("not_allowed", "interaction mode is unavailable for remote starts");
    }
    return this.runForgeCommands(frame, now);
  }

  /** update_appearance as the host answers it; refused like the host refuses theme CSS its sanitizer rejects. */
  private updateAppearance(frame: Extract<ClientFrame, { type: "update_appearance" }>): void {
    const refusal = this.appearanceUpdateRefusal;
    const match = refusal?.cssIncludes;
    if (refusal && (match === undefined || (frame.customThemes ?? []).some((theme) => theme.css?.includes(match)))) {
      this.emit({ ...this.fail("invalid_request", refusal.message), reqId: frame.reqId });
      return;
    }
    const next: ClientAppearanceSettings = { ...this.appearance };
    if (typeof frame.themeMode === "string") {
      next.themeMode = frame.themeMode;
    }
    if ("themeId" in frame) {
      if (typeof frame.themeId === "string" && frame.themeId.trim().length > 0) {
        next.themeId = frame.themeId.trim();
      } else {
        delete next.themeId;
      }
    }
    if (Array.isArray(frame.customThemes)) {
      next.customThemes = frame.customThemes as EnvironmentThemeRecord[];
    }
    if ("themeId" in frame && next.themeId !== this.appearance.themeId) {
      // As the host: a person's palette choice closes an open agent theme review.
      delete next.themeReview;
    }
    const layout = (frame as { readonly layout?: ClientAppearanceSettings["layout"] }).layout;
    if (layout) next.layout = { ...next.layout, ...layout };
    if (frame.themeAction) {
      const refused = applyFakeThemeAction(next, frame.themeAction, Date.parse(this.opts.now()));
      if (refused) {
        this.emit({ ...this.fail("invalid_request", refused), reqId: frame.reqId });
        return;
      }
    }
    this.appearance = next;
    this.emit({
      type: "command_result",
      reqId: frame.reqId,
      ok: true,
      value: { appearance: this.appearance } as unknown as CommandValue,
    });
    // Like the real host: every window, the sender included, gets the stored value.
    this.emit({ type: "appearance_updated", appearance: next });
  }
}

/**
 * The host's answer to a person's themeAction (goat2-host-kit appearance_review.rs apply_person_action), on a copy of
 * the stored value. Returns why it was refused, or null.
 */
function applyFakeThemeAction(next: ClientAppearanceSettings, action: AppearanceThemeAction, now: number): string | null {
  const review = next.themeReview;
  const history = [...(next.themeHistory ?? [])];
  const look = (id: string): AppearanceThemeSnapshot => ({
    id,
    savedAt: new Date(now).toISOString(),
    ...(next.themeId ? { themeId: next.themeId } : {}),
    ...(next.environmentTheme ? { environmentTheme: next.environmentTheme } : {}),
    ...(next.layout ? { layout: next.layout } : {}),
  });
  const putBack = (snapshot: AppearanceThemeSnapshot) => {
    if (snapshot.themeId) next.themeId = snapshot.themeId;
    else delete next.themeId;
    if (snapshot.environmentTheme) next.environmentTheme = snapshot.environmentTheme;
    else delete next.environmentTheme;
    if (snapshot.layout) next.layout = snapshot.layout;
    else delete next.layout;
  };
  switch (action.kind) {
    case "keep":
      if (review?.generation !== action.generation) return null;
      if (action.saveAs) {
        if (!next.environmentTheme) return "themeAction.saveAs needs an environment theme on screen";
        const copy = { ...next.environmentTheme, id: action.saveAs.id, label: action.saveAs.label };
        next.customThemes = [...(next.customThemes ?? []).filter((t) => t.id !== copy.id), copy];
      }
      delete next.themeReview;
      return null;
    case "revert": {
      if (review?.generation !== action.generation) return null;
      const index = history.findIndex((entry) => entry.id === review.snapshotId);
      const baseline = index >= 0 ? history.splice(index, 1)[0] : undefined;
      if (baseline) putBack(baseline);
      next.themeHistory = history;
      delete next.themeReview;
      return null;
    }
    case "restore": {
      const index = history.findIndex((entry) => entry.id === action.snapshotId);
      const target = index < 0 ? undefined : history.splice(index, 1)[0];
      if (!target) return "themeAction.snapshotId names no saved theme";
      if (!review) history.unshift(look("fake-snap-" + now));
      putBack(target);
      next.themeHistory = history.slice(0, 10);
      delete next.themeReview;
      return null;
    }
    case "resetToDefault":
      if (!review && (next.themeId || next.environmentTheme || next.layout)) history.unshift(look("fake-snap-" + now));
      delete next.themeId;
      delete next.environmentTheme;
      delete next.layout;
      delete next.themeReview;
      next.themeHistory = history.slice(0, 10);
      return null;
  }
}
