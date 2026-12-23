// FakeHost layer 5: run() commands for workspaces, worktrees, phones, devices, machines, terminals, sends, stops,
// the queue, delete/restore, projects, titles, settle/snooze and pins.
import {
effectiveThreadCwd
} from "../threadCwd.ts";
import { fakeCleanBuildArtifacts, fakeRemoveWorktree } from "../fakeWorktreeInventory.ts";
import { canNestThread, isParentRow } from "../../sidebar/threadParent.ts";
import { ATTACHMENT_UPLOAD_URL_TTL_MS,isKnownTurnItem } from "@goat2/contracts-rs";
import { persistenceEnabled, withoutPersistence } from "@goat2/client/persistence";
import { listFakeRefs } from "../fakeRefs.ts";
import { searchFakeThreads } from "../fakeSearch.ts";
import { demoProjectListing, demoSearchEntries } from "../fakeWorkspace.ts";
import type { CommandResult,ThreadCard,ThreadDeleteReceipt } from "../wire.ts";
import { TUI_HOLDS,type FakeThread,type RunFrame } from "./types.ts";
import { fakeHostCounters,cascadeStamp,demoWorkspace,blankCard } from "./helpers.ts";
import { runFakeBranchCommand } from "./branch.ts";
import { FakeHostStartCommands,type StartCommandType } from "./commands-start.ts";
import { fakeChatApproval } from "./chatApproval.ts";

/** Demo preset phone-scan: how long the pairing QR shows before the demo phone scans it. */
const PHONE_AUTO_SCAN_MS = 1_500;

/** The frame types runThreadCommands answers before handing the rest to runStartCommands. */
export type ThreadCommandType =
  | "respond_worktree_cleanup_preview" | "workspace_search_entries" | "workspace_search_contents" | "list_worktrees"
  | "remove_worktree" | "clean_worktree_build_artifacts" | "get_thread_workspace_status" | "restore_thread_workspace" | "run_storage_cleanup"
  | "create_phone_invite" | "answer_phone_pairing" | "create_attachment_upload_url" | "list_computer_use_apps"
  | "list_desktop_apps" | "revoke_computer_use_app" | "device_settings" | "list_bots" | "fleet_routing" | "cloud_agent"
  | "computer_use_permissions" | "computer_use_install_driver" | "live_view_take_control" | "live_view_release_control" | "live_view_navigate" | "live_view_close_tab" | "live_view_remote_guard" | "cancel_phone_invite"
  | "remove_phones" | "browse_directory" | "create_directory" | "workspace_create_directory" | "open_machine" | "set_machine_interest" | "set_machine_enabled"
  | "retry_machine" | "terminal_open_tui" | "terminal_list" | "terminal_close" | "terminal_clear" | "terminal_restart"
  | "list_refs" | "search_threads" | "locate_thread" | "send_input" | "send_chat_approval" | "resolve_request" | "work_stall_stop"
  | "work_stall_wait" | "stop_thread" | "stop_held_turn" | "goal_control" | "persistence_control" | "stop_agents" | "resume_queue"
  | "hold_queue" | "list_queued" | "create_side_chat" | "pre_compact_fork"
  | "edit_queued" | "cancel_queued" | "promote_to_steer" | "reorder_queued" | "change_thread" | "delete_thread"
  | "list_delete_receipts" | "restore_deleted_thread" | "purge_delete_receipt" | "create_project" | "update_project"
  | "delete_project" | "open_project_folder" | "regenerate_thread_title" | "rename_thread" | "archive_thread" | "clear_session" | "rewind_branch" | "switch_branch"
  | "settle_thread" | "unsettle_thread" | "snooze_thread" | "unsnooze_thread" | "set_auto_settle" | "pin_thread"
  | "unpin_thread" | "reorder_pinned_thread" | "set_thread_parent";

export abstract class FakeHostThreadCommands extends FakeHostStartCommands {

  protected runThreadCommands(frame: Extract<RunFrame, { type: ThreadCommandType | StartCommandType }>, now: string): Omit<CommandResult, "reqId"> {
    switch (frame.type) {
      case "respond_worktree_cleanup_preview": {
        if (!this.cleanupServed) return this.fail("not_available", "storage cleanup is not available on this host yet");
        // v1 respondWorktreeCleanupPreview: seen starts the one-day wait (none when confirmation is required), confirm runs it.
        const report = this.cleanupReport;
        const preview = report?.worktreePreview;
        if (!report || !preview || preview.id !== frame.previewId) return { type: "command_result", ok: false, error: { code: "conflict", reason: "preview_changed", message: "The cleanup preview changed.", retryable: false } };
        if (frame.response === "seen") {
          const seenAt = preview.seenAt ?? this.opts.now();
          this.cleanupReport = { ...report, worktreePreview: { ...preview, seenAt, activatesAt: preview.requiresConfirmation ? null : new Date(Date.parse(seenAt) + 86_400_000).toISOString() } };
          for (const subId of this.cleanupSubs) this.emitCleanup(subId);
        } else if (this.cleanupRunsServed && frame.background) {
          // One run at a time: a confirm during a run joins it.
          if (this.cleanupRun?.state !== "running") {
            const number = ++this.cleanupRunSeq;
            this.cleanupRun = { runId: `run-demo-${number}`, number, state: "running", trigger: "manual", startedAt: this.opts.now(), checked: 0, total: preview.plannedCount, counts: { removed: 0, kept: 0, failed: 0 } };
            for (const subId of this.cleanupSubs) this.emitCleanup(subId);
            if (!this.cleanupRunHeld) this.schedule(() => this.finishCleanupRun());
          }
          return this.ok({ storageCleanupReport: report, ...(this.cleanupRun ? { storageCleanupRun: this.cleanupRun } : {}) });
        } else {
          this.clearCleanupPreview();
        }
        return this.ok({});
      }
      // Workspace search (P3-F): names from the demo tree; the demo files have no contents, so no lines match.
      case "workspace_search_entries":
        return this.ok({ workspaceSearchEntries: demoSearchEntries(frame.input.query, Number(frame.input.limit), frame.input.kind) });
      case "workspace_search_contents":
        return this.ok({ workspaceSearchContents: { matches: [], truncated: false } });
      case "list_worktrees": {
        const inventory = this.worktreeInventory;
        if (!inventory) return this.fail("not_available", "Worktree inventory is not available on this host yet.");
        if (frame.repo !== undefined && frame.repo !== "/demo/project") return this.fail("invalid_request", "Unknown repository.");
        const worktrees = inventory.worktrees.filter(row => frame.repo === undefined || row.repository === frame.repo);
        const paths = new Set(worktrees.map(row => row.path));
        return this.ok({ worktreeInventory: { ...inventory, worktrees, snapshots: inventory.snapshots.filter(snapshot => frame.repo === undefined || paths.has(snapshot.worktreePath)) } });
      }
      case "remove_worktree": {
        if (!this.worktreeInventory || !this.worktreeRemovalAvailable) return this.fail("not_available", "Worktree removal is not available on this host yet.");
        const result = fakeRemoveWorktree(this.worktreeInventory, frame);
        return "error" in result ? { type: "command_result", ok: false, error: result.error } : this.ok({ worktreeRemoval: result.value });
      }
      case "clean_worktree_build_artifacts": {
        if (!this.worktreeInventory) return this.fail("not_available", "Cleaning build output is not available on this host yet.");
        const result = fakeCleanBuildArtifacts(this.worktreeInventory, frame.path);
        return "error" in result ? { type: "command_result", ok: false, error: result.error } : this.ok({ worktreeBuildArtifactsCleanup: result.value });
      }
      case "get_thread_workspace_status": {
        const card = this.world.threads[frame.threadId]?.card;
        const path = card?.workspace?.worktreePath;
        if (!this.world.workspaceRestoreScene || !path) return this.fail("not_available", "Worktree restore is not available.");
        const branch = card.workspace?.branch ?? "topic";
        const snapshot = { threadId: frame.threadId, worktreePath: path, branch, baseRef: "main", headSha: "abc", snapshotRef: "refs/goat/snapshots/demo", snapshotSha: "def", createdAt: now, reason: "cleanup" };
        return this.ok({ threadWorkspaceStatus: { threadId: frame.threadId, state: this.restoredWorktrees.has(frame.threadId) ? "present" : "cleaned", worktreePath: path, branch, snapshot } });
      }
      case "restore_thread_workspace": {
        const inventoryRow = this.worktreeInventory?.worktrees.find(row => row.missing && row.threads.some(thread => thread.threadId === frame.threadId));
        if (inventoryRow && inventoryRow.branch !== null) {
          inventoryRow.missing = false;
          const snapshot = this.worktreeInventory?.snapshots.find(item => item.threadId === frame.threadId);
          if (snapshot) snapshot.restoredAt = now;
          return this.ok({ threadWorkspaceRestore: { threadId: frame.threadId, worktreePath: inventoryRow.path, branch: inventoryRow.branch, headSha: "abc123", restoredFrom: snapshot ? "snapshot" : "branch", setupScript: "none" } });
        }
        const card = this.world.threads[frame.threadId]?.card;
        const path = card?.workspace?.worktreePath;
        if (!this.world.workspaceRestoreScene || !path) return this.fail("not_available", "Worktree restore is not available.");
        if (frame.threadId === "t-copy") return { type: "command_result", ok: false, error: { code: "conflict", reason: "snapshot_conflict", message: "Snapshot conflicts with the current worktree.", retryable: false } };
        this.restoredWorktrees.add(frame.threadId);
        return this.ok({ threadWorkspaceRestore: { threadId: frame.threadId, worktreePath: path, branch: card.workspace?.branch ?? "topic", headSha: "abc", restoredFrom: "snapshot", setupScript: "none" } });
      }
      case "run_storage_cleanup":
        return this.fail("not_available", "storage cleanup is not available on this host yet");
      case "create_phone_invite":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        this.phoneInviteCalls += 1;
        if (!this.phoneRelay && (this.lanScene === null || !/:\d+$/.test(this.lanStatus(this.lanScene).direct))) {
          return this.fail("not_available", "this machine has no relay a phone may dial and no private or Tailscale address");
        }
        const replacedInvite = this.phoneInvite;
        this.phoneInvite = { inviteId: `demo-invite-${String(++this.phoneSeq).padStart(4, "0")}`, qr: "goat-pair-demo", expiresAt: new Date(Date.now() + 600_000).toISOString() };
        if (replacedInvite !== null) this.endPhoneInvite(replacedInvite.inviteId, "replaced");
        if (this.phoneAutoScan !== null) {
          const { inviteId } = this.phoneInvite;
          const phone = this.phoneAutoScan;
          // The QR stays on screen for a moment first; a cancelled or replaced invite is not scanned.
          setTimeout(() => { if (this.phoneInvite?.inviteId === inviteId) this.scanPhoneInvite(phone.name, phone.platform, phone.code); }, PHONE_AUTO_SCAN_MS);
        }
        return this.ok({ phoneInvite: this.phoneInvite });
      case "answer_phone_pairing":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        {
          const pairing = this.phonePairings.get(frame.pairingId);
          if (!pairing) return this.unavailable("pairing_not_found", "not_found", "No such pairing waits.");
          if (frame.accept) this.phoneList.push({ id: this.phoneId("phone"), name: pairing.name, platform: pairing.platform, pairedAt: this.opts.now(), connected: true });
          this.endPairing(frame.pairingId, frame.accept ? "accepted" : "declined");
          if (frame.accept) this.emitPhones();
          return this.ok();
        }
      case "create_attachment_upload_url":
        if (this.uploadScene) {
          if (frame.threadId !== undefined && !this.world.threads[frame.threadId]) return this.fail("thread_not_found", "No such thread.");
          const token = `demo-${++this.uploadSeq}`;
          const attachmentId = `upload-${this.uploadSeq}`;
          const expiresAt = Date.parse(this.opts.now()) + ATTACHMENT_UPLOAD_URL_TTL_MS;
          this.uploads.set(token, { threadId: frame.threadId ?? null, draft: frame.threadId === undefined, attachment: frame.attachment, attachmentId, expiresAt });
          return this.ok({ attachmentUpload: { attachmentId, relativeUrl: `/api/attachments/upload/${token}`, expiresAt } });
        }
        return this.fail("not_available", "Attachment uploads are not available in this demo.");
      case "list_computer_use_apps": {
        if (this.computerUseAppsByThread === null) {
          return this.fail("not_available", "Computer use apps are not available in this demo.");
        }
        if (!this.world.threads[frame.threadId]) {
          return this.unavailable("thread_not_found", "not_found", "No such thread.");
        }
        const apps = [...(this.computerUseAppsByThread.get(frame.threadId) ?? [])].sort().map((app) => ({ app }));
        return this.ok({ computerUseApps: { threadId: frame.threadId, apps } });
      }
      case "list_desktop_apps": {
        if (this.desktopAppsListing === null) {
          return this.fail("not_available", "Desktop apps listing is not available in this demo.");
        }
        const allowed = frame.threadId ? new Set((this.computerUseAppsByThread?.get(frame.threadId) ?? []).map((a) => a.toLowerCase())) : new Set<string>();
        const apps = this.desktopAppsListing.apps.map((app) => ({
          ...app,
          alwaysAllowed: app.alwaysAllowed || allowed.has(app.id.toLowerCase()) || allowed.has(app.name.toLowerCase()),
        }));
        return this.ok({
          desktopApps: {
            ...this.desktopAppsListing,
            ...(frame.threadId !== undefined ? { threadId: frame.threadId } : {}),
            apps,
          },
        });
      }
      case "revoke_computer_use_app": {
        if (this.computerUseAppsByThread === null) {
          return this.fail("not_available", "Computer use apps are not available in this demo.");
        }
        if (!this.world.threads[frame.threadId]) {
          return this.unavailable("thread_not_found", "not_found", "No such thread.");
        }
        const remaining = (this.computerUseAppsByThread.get(frame.threadId) ?? []).filter((app) => app !== frame.app).sort();
        this.computerUseAppsByThread.set(frame.threadId, remaining);
        return this.ok({ computerUseApps: { threadId: frame.threadId, apps: remaining.map((app) => ({ app })) } });
      }
      case "device_settings":
        // Settings > Devices on another machine: the demo has none.
        return this.fail("not_available", "device settings are not available in the demo");
      case "list_bots":
        if (frame.machine && frame.machine.nodeId === this.world.botHomeNodeId) return this.ok({ bots: this.world.bots });
        return this.fail("not_available", "another machine's bots are not available in the demo");
      case "fleet_routing":
        // Fleet > Routing's Remote MCP Connect on another machine: the demo has none.
        return this.fail("not_available", "another machine's Remote MCP Connect is not available in the demo");
      case "cloud_agent":
        // Cloud agents (host_status.cloudAgents, never set here): the demo has none.
        return this.fail("not_available", "cloud agents are not available in the demo");
      case "computer_use_permissions":
        if (this.computerUsePermissionsFixture !== null) {
          return this.ok({ computerUsePermissions: this.computerUsePermissionsFixture });
        }
        return this.fail("not_available", "Computer use permissions are not available in this demo.");
      case "computer_use_install_driver": {
        // The demo installs at once where its permissions fixture offers the install.
        const fixture = this.computerUsePermissionsFixture;
        if (fixture === null || fixture.driverState !== "not_installed") {
          return this.fail("not_available", "Installing the computer use driver is not available in this demo.");
        }
        this.computerUsePermissionsFixture = { ...fixture, driverState: "installed", nextStep: null };
        return this.ok({ computerUseDriverInstall: { driverVersion: "0.73.1-goat.13", source: "installed" } });
      }
      case "live_view_take_control":
      case "live_view_release_control":
      case "live_view_navigate":
      case "live_view_close_tab":
        return this.fail("not_available", "Live view control is not available in this demo.");
      // No phone or other machine ever controls this demo's live views: nothing to pause or cut.
      case "live_view_remote_guard":
        return this.ok({ liveViewRemote: { sessions: [], paused: false } });
      case "cancel_phone_invite":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        if (this.phoneInvite?.inviteId === frame.inviteId) {
          this.phoneInvite = null;
          for (const [pairingId, pairing] of this.phonePairings) if (pairing.inviteId === frame.inviteId) this.endPairing(pairingId, "expired");
          this.endPhoneInvite(frame.inviteId, "cancelled");
        }
        return this.ok();
      case "remove_phones":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        this.phoneList = this.phoneList.filter((p) => !frame.phoneIds.includes(p.id));
        this.emitPhones();
        return this.ok();
      case "browse_directory": {
        if (frame.machine) {
          const refused = this.remoteAddProjectRefusal(frame.machine.nodeId, frame.machine.name);
          if (refused) return refused;
          const listing = this.world.machineBrowse?.[frame.machine.nodeId]?.[frame.partialPath];
          if (listing) return this.ok({ directoryBrowse: listing });
          return { type: "command_result", ok: false, error: { code: "not_found", reason: "path_missing", message: "The folder does not exist.", retryable: false } };
        }
        const error = this.browseErrors[frame.partialPath];
        if (error) return { type: "command_result", ok: false, error };
        const directoryBrowse = this.browseDirectories[frame.partialPath];
        if (directoryBrowse) return this.ok({ directoryBrowse });
        return this.fail("not_available", "Browsing the host's folders is not available in this demo.");
      }
      // New folder under a browsed folder: the folder joins that listing (this host's or the named machine's) and gets
      // its own empty listing, as the real host's next browse would answer.
      case "create_directory": {
        if (frame.machine) {
          const refused = this.remoteAddProjectRefusal(frame.machine.nodeId, frame.machine.name);
          if (refused) return refused;
        }
        const listings = frame.machine ? this.world.machineBrowse?.[frame.machine.nodeId] : this.browseDirectories;
        const refuse = (code: string, reason: string, message: string): Omit<CommandResult, "reqId"> =>
          ({ type: "command_result", ok: false, error: { code, reason, message, retryable: false } }) as Omit<CommandResult, "reqId">;
        const name = frame.name;
        if (name.trim() !== name || name === "." || name === ".." || /[\\/]/u.test(name) || name === ".git") {
          return refuse("invalid_request", "invalid_name", "The folder name is not valid.");
        }
        const home = listings?.["~/"]?.parentPath;
        const parent = (frame.parentPath.startsWith("~") && home ? home + frame.parentPath.slice(1) : frame.parentPath).replace(/\/+$/u, "");
        const found = listings ? Object.entries(listings).find(([, l]) => l.parentPath === parent) : undefined;
        if (!listings || !found) return refuse("not_found", "parent_missing", "The parent folder does not exist.");
        const [key, listing] = found;
        if (listing.entries.some((entry) => entry.name === name)) {
          return refuse("conflict", "already_exists", "A file or folder with this name already exists.");
        }
        const made = { name, fullPath: parent + "/" + name };
        listings[key] = { ...listing, entries: [...listing.entries, made].sort((a, b) => a.name.localeCompare(b.name)) };
        const empty = { parentPath: made.fullPath, entries: [] };
        listings[made.fullPath + "/"] = empty;
        if (frame.parentPath.endsWith("/")) listings[frame.parentPath + name + "/"] = empty;
        return this.ok({ directoryCreated: made });
      }
      // The Files tree's New folder in the demo workspace (a/b nests); a taken name is refused as the host does.
      case "workspace_create_directory": {
        const segments = frame.relativePath.split("/").filter((s) => s !== "" && s !== ".");
        const refuse = (code: string, reason: string, message: string): Omit<CommandResult, "reqId"> =>
          ({ type: "command_result", ok: false, error: { code, reason, message, retryable: false } }) as Omit<CommandResult, "reqId">;
        if (segments.length === 0 || segments.some((s) => s === ".." || s === ".git" || s.trim() !== s)) {
          return refuse("invalid_request", "invalid_name", "The folder name is not valid.");
        }
        const created = this.createdWorkspaceFolders.get(frame.cwd) ?? new Set<string>();
        const path = segments.join("/");
        const parent = segments.slice(0, -1).join("/");
        const listed = demoProjectListing(frame.cwd, parent)?.entries.some((entry) => entry.path === path) ?? false;
        if (listed || created.has(path)) return refuse("conflict", "already_exists", "A file or folder with this name already exists.");
        for (let depth = 1; depth <= segments.length; depth++) created.add(segments.slice(0, depth).join("/"));
        this.createdWorkspaceFolders.set(frame.cwd, created);
        return this.ok({ workspaceDirectoryCreated: { relativePath: path } });
      }
      case "open_machine":
      case "set_machine_interest":
        return frame.machine.nodeId === "demo-local" || frame.machine.nodeId === this.world.botHomeNodeId
          ? this.ok()
          : this.fail("not_available", "This machine is not available in the demo.");
      case "set_machine_enabled":
      case "retry_machine": {
        const snapshot = this.fleetOverride;
        const index = snapshot?.machines.findIndex((m) => m.status.machine.nodeId === frame.machine.nodeId) ?? -1;
        const machine = index > 0 ? snapshot?.machines[index] : undefined;
        const status = machine?.status;
        const blocked = snapshot?.alerts?.some((a) => a.kind === "identity" && a.machine.nodeId === frame.machine.nodeId);
        if (!snapshot || !machine || !status || blocked || (frame.type === "set_machine_enabled" ? status.enabled === undefined : status.link === undefined || status.enabled === false)) {
          return this.fail("not_available", "This machine setting is not available in the demo.");
        }
        const link = status.link === undefined ? undefined : { phase: frame.type === "set_machine_enabled" && !frame.enabled ? "idle" : "reconnecting" };
        const nextStatus = { ...status, ...(frame.type === "set_machine_enabled" ? { enabled: frame.enabled } : {}), ...(link === undefined ? {} : { link }) };
        this.showFleetSnapshot({ ...snapshot, machines: snapshot.machines.map((m, i) => i === index ? { ...m, status: nextStatus } : m) });
        return this.ok();
      }
      case "terminal_open_tui":
        return this.openTui(frame);
      case "terminal_list":
        return this.ok({ threadId: frame.threadId, terminals: this.terminals.list(frame.threadId) });
      case "terminal_close":
        return this.terminals.close(frame.terminalId) ? this.ok({ accepted: true })
          : this.unavailable("terminal_not_found", "not_found", "No such terminal.");
      case "terminal_clear":
        // goat2-host clear: accepted for a terminal it owns, live or ended; one it removed (closed or restarted) or never
        // had is herdr-core's not_found, answered invalid_request.
        return this.terminals.clear(frame.terminalId) ? this.ok({ accepted: true })
          : this.fail("invalid_request", `no terminal ${frame.terminalId}`);
      case "terminal_restart": {
        if (!frame.cols || !frame.rows) return this.fail("invalid_request", "cols and rows must be at least 1");
        if ([...this.tuiTerminals.values()].includes(frame.terminalId)) {
          return this.fail("not_allowed", `terminal ${frame.terminalId} is a session's terminal hand-off; close it and open the session again`);
        }
        const terminal = this.terminals.restart(frame.terminalId, frame.cols, frame.rows);
        return terminal ? this.ok({ threadId: terminal.threadId, terminal })
          : this.fail("invalid_request", `no terminal ${frame.terminalId}`);
      }
      case "list_refs": {
        const { reqId: _reqId, clientRequestId: _clientRequestId, type: _type, machine, ...input } = frame;
        if (!frame.cwd.startsWith("/")) return this.fail("invalid_request", "cwd must be an absolute path");
        const repo = machine ? this.world.remoteRefs?.[machine.nodeId]?.[frame.cwd] : this.world.refs?.[frame.cwd];
        return this.ok({ listRefs: listFakeRefs(repo, input) });
      }
      case "search_threads": {
        // As goat2-host (search/ws.rs): v1's query bounds (2..=200 once trimmed) and limit 1..=50.
        const chars = [...frame.query.trim()].length;
        if (chars < 2 || chars > 200) return this.fail("invalid_request", "query must be 2 to 200 characters");
        if (frame.limit !== undefined && (frame.limit < 1 || frame.limit > 50)) return this.fail("invalid_request", "limit must be 1 to 50");
        return this.ok({ searchThreads: searchFakeThreads(Object.values(this.world.threads), frame) });
      }
      case "locate_thread":
        // The demo is one machine: a thread is here or nowhere (goat2-host ws/locate_thread.rs asks linked machines).
        return this.ok({ threadLocation: { threadId: frame.threadId, outcome: this.world.threads[frame.threadId] ? "local" : "not_found" } });
      case "send_input": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const unbound = this.bindUploads(frame.threadId, frame.attachments);
        if (unbound) return unbound;
        if (this.tuiHolds(t.card.id)) return this.fail("not_allowed", TUI_HOLDS);
        if (frame.workspaceStrategy !== undefined) {
          // As P5-W's host (goat2 ef82434, core/commands.rs): only a thread's first message chooses its workspace.
          if (t.card.workspace || t.lines.some((l) => l.type === "input.accepted")) return this.fail("not_allowed", "The workspace is chosen with a thread's first message; this thread already has one.");
          t.card.workspace = demoWorkspace(t.card.engine.cwd, frame.workspaceStrategy, t.card.id);
          const resolved = effectiveThreadCwd({ ...t.card, effectiveCwd: undefined });
          if (resolved) t.card.effectiveCwd = resolved;
          else delete t.card.effectiveCwd;
        }
        const open = this.openRequestIds(t);
        for (const entry of t.lines.filter((entry) => entry.type === "request.opened" && entry.kind === "usage_limit" && open.has(entry.requestId))) {
          if (entry.type === "request.opened") this.append(t, { type: "request.resolved", requestId: entry.requestId, outcome: "withdrawn" });
        }
        const inputId = `in-${frame.clientRequestId}`;
        // As the host: with no active run and nothing older waiting the input is admitted to start the next run
        // (startsRun); a person's input runs alone, so behind a run or a start in flight it waits in the queue.
        const startsRun = !this.activeRun(t) && !this.starts.has(t.card.id) && this.queued(t).length === 0;
        this.append(t, { type: "input.accepted", inputId, from: { kind: "user" }, mode: frame.mode, text: frame.text, clientRequestId: frame.clientRequestId, ...(frame.attachments ? { attachments: frame.attachments.map(({ blob, ...attachment }) => ({ ...attachment, ...(blob == null ? {} : { blob }) })) } : {}), ...(frame.contextRecords?.length ? { contextRecords: frame.contextRecords } : {}), ...(startsRun ? { startsRun: true as const } : {}) });
        if (startsRun) this.admitStart(t, inputId);
        // A send releases a held queue (host: Stop hold): the oldest waiting input runs first.
        else {
          const oldest = !this.activeRun(t) && !this.starts.has(t.card.id) ? this.queued(t)[0] : undefined;
          if (oldest !== undefined) this.startDemoRun(t, [oldest]);
          else this.touch(t, {});
        }
        return this.ok({ threadId: t.card.id, inputId });
      }
      case "send_chat_approval": {
        const check = fakeChatApproval(this.world.threads[frame.threadId], frame, (t) => this.openRequestIds(t));
        return "error" in check ? check.error : this.runThreadCommands({ type: "resolve_request", reqId: frame.reqId, clientRequestId: frame.clientRequestId, threadId: frame.threadId, requestId: check.requestId, outcome: check.outcome }, now);
      }
      case "resolve_request": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const open = this.openRequestIds(t);
        if (!open.has(frame.requestId)) return this.fail("request_not_found", "That request is no longer open.");
        const limit = t.lines.find((entry) => entry.type === "request.opened" && entry.requestId === frame.requestId && entry.kind === "usage_limit");
        if (limit) {
          if (frame.outcome !== "cancel") return this.fail("invalid_request", "Usage limit requests can only be dismissed.");
          for (const entry of t.lines.filter((entry) => entry.type === "request.opened" && entry.kind === "usage_limit" && open.has(entry.requestId))) {
            if (entry.type === "request.opened") this.append(t, { type: "request.resolved", requestId: entry.requestId, outcome: "cancel", text: "dismissed" });
          }
          const stillOpen = this.openRequestIds(t).size > 0;
          this.touch(t, { status: stillOpen ? "needs_you" : this.activeRun(t) ? "running" : "idle", needsYou: stillOpen ? t.card.needsYou : null });
          return this.ok({ threadId: t.card.id, requestId: frame.requestId });
        }
        // Check the answer against the waiting item's choices, as the engine would.
        const waiting = t.lines.flatMap((l) => (l.type === "item.completed" && isKnownTurnItem(l.item) && (l.item.type === "approval_request" || l.item.type === "user_input_request") && l.item.requestId === frame.requestId ? [l.item] : []))[0];
        if (waiting?.type === "approval_request") {
          const offered = waiting.options?.map((o) => o.decision) ?? ["accept", "decline"];
          if (!offered.includes(frame.outcome as never)) return this.fail("invalid_request", "That choice was not offered.");
        }
        if (waiting?.type === "user_input_request") {
          const missing = waiting.questions.filter((q) => q.required !== false && frame.answers?.[q.id] === undefined);
          // Like the host (actor.rs answer check): a question takes answered, or cancel / decline without answers.
          if (frame.outcome !== "cancel" && frame.outcome !== "decline" && (frame.outcome !== "answered" || missing.length)) return this.fail("invalid_request", "Answer the required questions.");
        }
        this.append(t, { type: "request.resolved", requestId: frame.requestId, outcome: frame.outcome, ...(frame.optionId ? { optionId: frame.optionId } : {}), ...(frame.text ? { text: frame.text } : {}), ...(frame.answers ? { answers: frame.answers } : {}) });
        if (frame.answers && typeof window !== "undefined") (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers = frame.answers; // tests read it
        const stillOpen = this.openRequestIds(t).size > 0;
        this.touch(t, { status: stillOpen ? "needs_you" : this.activeRun(t) ? "running" : "idle", needsYou: stillOpen ? t.card.needsYou : null });
        return this.ok({ threadId: t.card.id, requestId: frame.requestId });
      }
      case "work_stall_stop": {
        if (!this.botStallStopServed) return this.unavailable("not_available", "unavailable", "This host cannot stop stalled work.");
        for (const [botId, rows] of this.botWorkRows) {
          const i = rows.findIndex((r) => r.threadId === frame.threadId && r.state === "no_progress" && Date.parse(r.since) === Date.parse(frame.lastActivityAt));
          const w = this.world.threads[frame.threadId];
          if (i < 0 || !w) continue;
          // S2b: only that exact run, still the active one; a stale request stops nothing.
          if (w.card.activeRunId !== frame.runId) return this.unavailable("stall_not_found", "not_found", "This work is not stalled any more.");
          this.stopRun(w);
          const next = rows.map((r, j) => (j === i ? { ...r, state: "done", since: this.opts.now() } : r));
          this.botWorkRows.set(botId, next);
          this.stallStops.push({ threadId: frame.threadId, runId: frame.runId, lastActivityAt: frame.lastActivityAt });
          for (const sub of this.cardSubs) this.emit({ type: "bot_work_changed", subId: sub, botId, rows: next });
          return this.ok({});
        }
        return this.unavailable("stall_not_found", "not_found", "This work is not stalled any more.");
      }
      case "work_stall_wait": {
        for (const [botId, rows] of this.botWorkRows) {
          const i = rows.findIndex((r) => r.threadId === frame.threadId && r.state === "no_progress" && Date.parse(r.since) === Date.parse(frame.lastActivityAt));
          if (i < 0) continue;
          const next = rows.map((r, j) => (j === i ? { ...r, state: "working", since: this.opts.now() } : r));
          this.botWorkRows.set(botId, next);
          this.stallWaits.push({ threadId: frame.threadId, runId: frame.runId, lastActivityAt: frame.lastActivityAt });
          for (const sub of this.cardSubs) this.emit({ type: "bot_work_changed", subId: sub, botId, rows: next });
          return this.ok({});
        }
        return this.unavailable("stall_not_found", "not_found", "This work is not stalled any more.");
      }
      case "stop_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        this.stopRun(t);
        return this.ok({ threadId: t.card.id });
      }
      case "stop_held_turn": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (
          t.card.startHold?.reason === "unowned_turn" &&
          t.card.startHold.nativeTurnId === frame.nativeTurnId
        ) {
          const { startHold: _sh, ...rest } = t.card;
          t.card = rest;
          this.touch(t, {});
          return this.ok({ threadId: t.card.id, stopHeldTurnOutcome: "stopping" });
        }
        return this.ok({ threadId: t.card.id, stopHeldTurnOutcome: "none" });
      }
      case "persistence_control": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const { card } = t;
        const selection = card.engine.modelSelection;
        const started = t.lines.findLast((line) => line.type === "run.started");
        if (started?.type !== "run.started" || started.runId !== frame.expectedRunId ||
            !card.engineRef?.id || started.engineRef?.id !== card.engineRef.id ||
            started.engineRef.driver !== card.engineRef.driver || card.engine.providerInstanceId !== selection.instanceId ||
            !persistenceEnabled(selection) || !this.supportsPersistenceMode(selection) || card.handoffPending ||
            card.fenced || card.archivedAt || card.goal?.status === "active" || card.goal?.status === "activating" ||
            this.tuiHolds(card.id)) return this.fail("not_allowed", "Persistence is unavailable for this thread.");
        const run = this.activeRun(t);
        if (frame.action === "pause") {
          if (!run || run !== frame.expectedRunId || card.activeRunId !== run) return this.fail("stale_run", "This run is no longer active.");
          this.stopRun(t, true);
          return this.ok({ threadId: card.id });
        }
        if (frame.action !== "resume" || !card.persistencePausedRunId || card.persistencePausedRunId !== frame.expectedRunId ||
            run || card.activeRunId || card.status !== "idle" || this.starts.has(card.id) || this.queued(t).length || this.openRequestIds(t).size) {
          return this.fail("stale_run", "This run can no longer be resumed.");
        }
        const inputId = `persist:demo:${frame.expectedRunId}`;
        this.setQueueHeld(t, false);
        this.append(t, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup",
          text: "Continue the paused task.", clientRequestId: `persistence-resume:${frame.expectedRunId}`, startsRun: true });
        this.admitStart(t, inputId);
        return this.ok({ threadId: card.id, inputId });
      }
      case "goal_control": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const current = t.card.goal ?? null;
        if (frame.action === "clear") {
          const hadGoal = current !== null;
          const { goal: _g, ...rest } = t.card;
          t.card = rest;
          this.append(t, { type: "goal.updated", goal: null });
          this.touch(t, {});
          return this.ok({ threadId: t.card.id, goalControl: { cleared: hadGoal } });
        }
        if (!current) {
          return this.fail("not_available", "No goal is set.");
        }
        const nextGoal = {
          ...current,
          status: frame.action === "pause" ? ("paused" as const) : ("active" as const),
        };
        t.card = { ...t.card, goal: nextGoal };
        this.append(t, { type: "goal.updated", goal: nextGoal });
        this.touch(t, {});
        return this.ok({ threadId: t.card.id, goalControl: { goal: nextGoal, cleared: false } });
      }
      case "stop_agents": {
        // Like the contract's decoder: each agent once (a child by threadId, a native subagent by driver + subagentId).
        const keys = frame.targets.map((t) => (t.kind === "thread" ? `t:${t.threadId}` : `n:${t.driver}:${t.subagentId}`));
        if (new Set(keys).size !== keys.length) return this.fail("invalid_request", "invalid client frame");
        if (!this.world.threads[frame.threadId]) return this.fail("thread_not_found", "No such thread.");
        return this.ok({ stopAgents: frame.targets.map((target) => this.stopAgent(frame.threadId, target)) });
      }
      case "list_queued": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        return this.ok({ threadId: t.card.id, queueState: this.queueSnapshot(t) });
      }
      case "hold_queue": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const currentRev = this.currentQueueRevision(t);
        if (frame.expectedQueueRevision !== undefined && frame.expectedQueueRevision !== currentRev) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "conflict",
              reason: "queue_revision_mismatch",
              message: `queue revision mismatch: expected ${frame.expectedQueueRevision}, current ${currentRev}`,
              retryable: true,
              details: { expectedQueueRevision: frame.expectedQueueRevision, currentQueueRevision: currentRev },
            },
          };
        }
        const held = frame.held ?? true;
        if (!held && this.tuiHolds(t.card.id)) return this.fail("not_allowed", TUI_HOLDS);
        this.setQueueHeld(t, held);
        if (!held) {
          const oldest = this.queued(t)[0];
          if (!this.activeRun(t) && oldest !== undefined) this.startDemoRun(t, [oldest]);
        }
        return this.ok({ threadId: t.card.id, queueState: this.queueSnapshot(t) });
      }
      case "resume_queue": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const currentRev = this.currentQueueRevision(t);
        if (frame.expectedQueueRevision !== undefined && frame.expectedQueueRevision !== currentRev) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "conflict",
              reason: "queue_revision_mismatch",
              message: `queue revision mismatch: expected ${frame.expectedQueueRevision}, current ${currentRev}`,
              retryable: true,
              details: { expectedQueueRevision: frame.expectedQueueRevision, currentQueueRevision: currentRev },
            },
          };
        }
        // goat2-host keeps the queue held while the session's TUI runs (core/actor.rs ResumeQueue: check_tui_free).
        if (this.tuiHolds(t.card.id)) return this.fail("not_allowed", TUI_HOLDS);
        this.setQueueHeld(t, false);
        const oldest = this.queued(t)[0];
        if (!this.activeRun(t) && oldest !== undefined) this.startDemoRun(t, [oldest]);
        return this.ok({ threadId: t.card.id, queueState: this.queueSnapshot(t) });
      }
      case "edit_queued":
      case "cancel_queued":
      case "promote_to_steer": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.type !== "promote_to_steer" && frame.expectedQueueRevision !== undefined) {
          const currentRev = this.currentQueueRevision(t);
          if (frame.expectedQueueRevision !== currentRev) {
            return {
              type: "command_result",
              ok: false,
              error: {
                code: "conflict",
                reason: "queue_revision_mismatch",
                message: `queue revision mismatch: expected ${frame.expectedQueueRevision}, current ${currentRev}`,
                retryable: true,
                details: { expectedQueueRevision: frame.expectedQueueRevision, currentQueueRevision: currentRev },
              },
            };
          }
        }
        if (!this.queued(t).includes(frame.inputId)) return this.fail("not_queued", "That message already left the queue.");
        if (frame.type === "edit_queued") this.append(t, { type: "input.changed", inputId: frame.inputId, text: frame.text });
        if (frame.type === "cancel_queued") this.append(t, { type: "input.changed", inputId: frame.inputId, cancelled: true });
        if (frame.type === "promote_to_steer") {
          this.append(t, { type: "input.changed", inputId: frame.inputId, mode: "steer" });
          const run = this.activeRun(t);
          if (run) this.append(t, { type: "input.delivered", inputId: frame.inputId, runId: run, as: "steer", outcome: "accepted" });
        }
        this.touch(t, {});
        return this.ok({ threadId: t.card.id, inputId: frame.inputId, queueState: this.queueSnapshot(t) });
      }
      case "reorder_queued": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const currentRev = this.currentQueueRevision(t);
        if (frame.expectedQueueRevision !== undefined && frame.expectedQueueRevision !== currentRev) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "conflict",
              reason: "queue_revision_mismatch",
              message: `queue revision mismatch: expected ${frame.expectedQueueRevision}, current ${currentRev}`,
              retryable: true,
              details: { expectedQueueRevision: frame.expectedQueueRevision, currentQueueRevision: currentRev },
            },
          };
        }
        const q = this.queued(t);
        // As the host (actor.rs Reorder): screens list only waiting inputs, so an input starting the next run that the
        // reorder does not name keeps its place at the front.
        const starting = (this.starts.get(t.card.id)?.inputIds ?? []).filter((id) => q.includes(id) && !frame.inputIds.includes(id));
        const order = [...starting, ...frame.inputIds];
        if (order.length !== q.length || order.some((id) => !q.includes(id))) return this.fail("not_queued", "The queue changed; reload it.");
        order.forEach((id, position) => { if (q[position] !== id) this.append(t, { type: "input.changed", inputId: id, position }); });
        this.touch(t, {});
        return this.ok({ threadId: t.card.id, queueState: this.queueSnapshot(t) });
      }
      case "create_side_chat": {
        const parent = this.world.threads[frame.threadId];
        if (!parent) return this.fail("thread_not_found", "No such main thread.");
        if (parent.card.sideChatOf) return this.fail("not_allowed", "A side chat must be an independent user thread beside a main thread.");
        if (parent.card.archivedAt) return this.fail("not_allowed", "Unarchive the main thread before opening a new side chat.");
        const id = `t-${frame.clientRequestId}`;
        const title = frame.title?.trim() || `Side ${Object.values(this.world.threads).filter((x) => x.card.sideChatOf === parent.card.id).length + 1}`;
        const modelSelection = frame.modelSelection ?? withoutPersistence(parent.card.engine.modelSelection);
        const card = blankCard(id, "user", title, now, {
          botId: null,
          parent: null,
          model: modelSelection.model,
          cwd: effectiveThreadCwd(parent.card) ?? parent.card.engine.cwd,
        });
        if (parent.card.projectId) card.projectId = parent.card.projectId;
        card.sideChatOf = parent.card.id;
        card.engine = {
          ...parent.card.engine,
          providerInstanceId: modelSelection.instanceId,
          modelSelection,
        };
        if (parent.card.workspace) card.workspace = parent.card.workspace;
        const created: FakeThread = { card, lines: [] };
        this.world.threads[id] = created;
        this.append(created, {
          type: "thread.created",
          kind: "user",
          title,
          botId: null,
          parent: null,
          sideChatOf: parent.card.id,
          engine: card.engine,
          followUpMode: "steer",
          projectId: card.projectId ?? null,
          ...(card.workspace ? { workspace: card.workspace } : {}),
        });
        if (frame.prompt?.trim()) {
          const inputId = `in-${frame.clientRequestId}`;
          this.append(created, {
            type: "input.accepted",
            inputId,
            from: { kind: "user" },
            mode: "followup",
            text: frame.prompt,
            clientRequestId: frame.clientRequestId,
            ...(frame.contextRecords?.length ? { contextRecords: frame.contextRecords } : {}),
          });
          this.startDemoRun(created, [inputId]);
        } else {
          this.touch(created, {});
        }
        return this.ok({ threadId: id, sideChat: { threadId: id, parentThreadId: parent.card.id, title } });
      }
      case "pre_compact_fork": {
        const source = this.world.threads[frame.threadId];
        if (!source) return this.fail("thread_not_found", "No such thread.");
        const usage = source.card.contextUsage;
        const maxTokens = usage?.maxTokens ?? 0;
        const usedTokens = usage?.lastUsedTokens ?? usage?.usedTokens ?? 0;
        const usageRatio = maxTokens > 0 ? Math.min(1, usedTokens / maxTokens) : 0;
        if (!frame.force && usageRatio < 0.65) {
          return this.fail("not_allowed", "context usage is below the 65% pre-compaction threshold; pass force=true to fork anyway");
        }
        const id = `thr-fork-${++fakeHostCounters.cardSeq}`;
        const title = frame.title?.trim() || `${source.card.title} (checkpoint)`;
        const { contextUsage: _cu, persistencePausedRunId: _paused, ...sourceRest } = source.card;
        const forkedFrom = { threadId: source.card.id, epoch: source.card.epoch, seq: source.card.appliedSeq, runId: null };
        const card: ThreadCard = {
          ...sourceRest,
          engine: { ...sourceRest.engine, modelSelection: withoutPersistence(sourceRest.engine.modelSelection) },
          id,
          title,
          status: "idle",
          appliedSeq: 1,
          cardSeq: ++fakeHostCounters.cardSeq,
          updatedAt: now,
          createdAt: now,
          handoffPending: { contextHandoffId: `ch-${id}` },
          forkedFrom,
        };
        const forked: FakeThread = {
          card,
          lines: [{
            v: 1,
            seq: 1,
            at: now,
            type: "thread.created",
            kind: "user",
            title,
            botId: null,
            parent: null,
            forkedFrom,
            engine: card.engine,
            followUpMode: card.followUpMode,
            projectId: card.projectId ?? null,
            ...(card.workspace ? { workspace: card.workspace } : {}),
          }],
        };
        this.world.threads[id] = forked;
        for (const sub of this.cardSubs) this.emit({ type: "card_changed", subId: sub, card });
        const checkpointSummary = {
          primaryRequestAndIntent: source.card.title,
          keyTechnicalConcepts: [],
          filesAndCodeSections: [],
          errorsAndFixes: [],
          problemSolving: [],
          allUserMessages: [],
          pendingTasks: [],
          currentWork: source.card.title,
        };
        return this.ok({
          threadId: id,
          preCompactFork: {
            threadId: id,
            sourceThreadId: source.card.id,
            usedTokens,
            maxTokens,
            usageRatio,
            thresholdRatio: 0.65,
            checkpointSummary,
            renderedMarkdown: `## 1. Primary Request and Intent\n${source.card.title}`,
          },
        });
      }
      case "change_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.modelSelection && (persistenceEnabled(frame.modelSelection) || persistenceEnabled(t.card.engine.modelSelection)) && this.activeRun(t)) {
          return this.fail("not_allowed", "Stop the current run before changing persistence.");
        }
        if (frame.interactionMode === "plan" || (frame.modelSelection && frame.interactionMode !== "default" && t.card.interactionMode === "plan")) {
          let providers = this.lastProviders;
          if (providers.length === 0 && this.world.providers) this.world.providers.onList((list) => { providers = list; })();
          const support = providers.find((p) => p.instanceId === (frame.modelSelection?.instanceId ?? t.card.engine.providerInstanceId))?.planMode;
          if (!support?.supported) return this.fail("not_allowed", support?.reason ?? "the selected provider does not support Plan mode");
        }
        this.append(t, { type: "thread.changed", ...(frame.modelSelection ? { modelSelection: frame.modelSelection } : {}), ...(frame.runtimeMode ? { runtimeMode: frame.runtimeMode } : {}), ...(frame.interactionMode ? { interactionMode: frame.interactionMode } : {}), ...(frame.followUpMode ? { followUpMode: frame.followUpMode } : {}) });
        this.touch(t, { engine: { ...t.card.engine, ...(frame.modelSelection ? { modelSelection: frame.modelSelection } : {}), ...(frame.runtimeMode ? { runtimeMode: frame.runtimeMode } : {}), ...(frame.interactionMode ? { interactionMode: frame.interactionMode } : {}) }, ...(frame.interactionMode ? { interactionMode: frame.interactionMode } : {}), ...(frame.followUpMode ? { followUpMode: frame.followUpMode } : {}) });
        if (frame.runtimeMode) {
          const i = this.world.bots.findIndex((bot) => bot.sessionThreadId === frame.threadId);
          const previousBot = this.world.bots[i];
          if (previousBot) {
            const bot = { ...previousBot, runtimeMode: frame.runtimeMode };
            this.world.bots[i] = bot;
            for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
          }
        }
        return this.ok({ threadId: t.card.id });
      }
      case "delete_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const deletedMs = Date.parse(now);
        const expiresAt = new Date((Number.isFinite(deletedMs) ? deletedMs : Date.now()) + 7 * 24 * 60 * 60 * 1000).toISOString();
        const receiptId = `del-fake-${++this.deleteReceiptCounter}`;
        const receipt: ThreadDeleteReceipt = {
          receiptId,
          threadId: t.card.id,
          ...(t.card.title ? { title: t.card.title } : {}),
          ...(t.card.projectId ? { projectId: t.card.projectId } : {}),
          ...(t.card.workspace?.branch ? { branch: t.card.workspace.branch } : {}),
          deletedAt: now,
          expiresAt,
        };
        this.deleteReceipts.set(receiptId, {
          receipt,
          snapshot: { card: { ...t.card }, lines: [...t.lines], ...(t.assets ? { assets: { ...t.assets } } : {}) },
        });
        this.removeThread(frame.threadId);
        return this.ok({ threadId: frame.threadId, deleteReceipt: receipt });
      }
      case "list_delete_receipts": {
        const nowMs = Date.parse(now);
        const active: ThreadDeleteReceipt[] = [];
        for (const [id, entry] of this.deleteReceipts) {
          const expMs = Date.parse(entry.receipt.expiresAt);
          if (Number.isFinite(nowMs) && Number.isFinite(expMs) && nowMs > expMs) {
            this.deleteReceipts.delete(id);
            continue;
          }
          if (!entry.receipt.restoredAt) active.push(entry.receipt);
        }
        active.sort((a, b) => b.deletedAt.localeCompare(a.deletedAt) || b.receiptId.localeCompare(a.receiptId));
        return this.ok({ deleteReceipts: active });
      }
      case "restore_deleted_thread": {
        const entry = this.deleteReceipts.get(frame.receiptId);
        if (!entry) return this.fail("invalid_request", `Delete receipt "${frame.receiptId}" was not found.`);
        if (entry.receipt.restoredAt) return this.fail("not_allowed", `Delete receipt "${frame.receiptId}" has already been restored.`);
        const nowMs = Date.parse(now);
        const expMs = Date.parse(entry.receipt.expiresAt);
        if (Number.isFinite(nowMs) && Number.isFinite(expMs) && nowMs > expMs) {
          this.deleteReceipts.delete(frame.receiptId);
          return this.fail("not_allowed", `Delete receipt "${frame.receiptId}" has expired and can no longer be restored.`);
        }
        if (this.world.threads[entry.receipt.threadId]) {
          return this.fail("not_allowed", `Thread ${entry.receipt.threadId} already exists and cannot be overwritten by restore.`);
        }
        const restoredCard: ThreadCard = { ...entry.snapshot.card, cardSeq: ++fakeHostCounters.cardSeq };
        this.world.threads[restoredCard.id] = { card: restoredCard, lines: [...entry.snapshot.lines], ...(entry.snapshot.assets ? { assets: { ...entry.snapshot.assets } } : {}) };
        entry.receipt = { ...entry.receipt, restoredAt: now };
        for (const subId of this.cardSubs) this.emit({ type: "card_changed", subId, card: restoredCard });
        return this.ok({ threadId: restoredCard.id });
      }
      case "purge_delete_receipt": {
        const entry = this.deleteReceipts.get(frame.receiptId);
        if (!entry) return this.fail("invalid_request", `Delete receipt "${frame.receiptId}" was not found.`);
        if (entry.receipt.restoredAt) return this.fail("not_allowed", `Delete receipt "${frame.receiptId}" has already been restored.`);
        this.deleteReceipts.delete(frame.receiptId);
        return this.ok({ purgedDeleteReceiptId: frame.receiptId });
      }
      case "create_project":
      case "update_project":
      case "delete_project":
      case "open_project_folder":
        return this.projectCommand(frame, now);
      case "regenerate_thread_title": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (t.card.titleRegeneration) {
          const previous = { requestId: t.card.titleRegeneration.requestId, outcome: "failed" as const, message: "Title generation failed.", completedAt: now };
          this.append(t, { type: "thread.changed", lastTitleRegeneration: previous });
          delete t.card.titleRegeneration;
          this.touch(t, { lastTitleRegeneration: previous });
        }
        const pending = { requestId: frame.clientRequestId, startedAt: now };
        this.append(t, { type: "thread.changed", titleRegeneration: pending });
        this.touch(t, { titleRegeneration: pending });
        setTimeout(() => {
          if (this.world.threads[t.card.id] !== t || t.card.titleRegeneration?.requestId !== pending.requestId) return;
          const title = "New conversation";
          const result = { requestId: pending.requestId, outcome: "renamed" as const, completedAt: this.opts.now() };
          this.append(t, { type: "thread.changed", title, titleSource: "auto", lastTitleRegeneration: result });
          delete t.card.titleRegeneration;
          this.touch(t, { title, titleSource: "auto", lastTitleRegeneration: result });
        }, 10);
        return this.ok({ threadId: t.card.id });
      }
      case "rename_thread":
      case "archive_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.type === "rename_thread") { this.append(t, { type: "thread.changed", title: frame.title }); this.touch(t, { title: frame.title }); }
        else {
          // As the host (commands.rs archive_thread): a side chat archives alone; a main thread's archive takes its live
          // side chats with the same stamp, and unarchiving releases only those.
          // Like the host, a cascade stamps nanoseconds and a direct archive milliseconds, so a side chat archived on
          // its own in the same millisecond as its main thread is never taken for part of the cascade.
          const setArchived = (x: FakeThread, archivedAt: string | null) => { this.append(x, { type: "thread.changed", archivedAt }); this.touch(x, { archivedAt }); };
          if (t.card.sideChatOf) setArchived(t, frame.archived ? now : null);
          else if ((t.card.archivedAt !== null) !== frame.archived) {
            const sides = Object.values(this.world.threads).filter((x) => x.card.sideChatOf === t.card.id);
            const was = t.card.archivedAt;
            const cascade = cascadeStamp(now);
            // Side chats first, in the host's order (where a failure part way leaves the main thread open for a retry;
            // the demo host never fails part way).
            for (const side of sides) {
              if (frame.archived && side.card.archivedAt === null) setArchived(side, cascade);
              if (!frame.archived && was !== null && side.card.archivedAt === was) setArchived(side, null);
            }
            setArchived(t, frame.archived ? cascade : null);
          }
        }
        return this.ok({ threadId: t.card.id });
      }
      case "clear_session": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const reason = frame.reason ?? (t.card.kind === "bot" ? "bot_session_reset" : "user_clear");
        this.append(t, { type: "session.cleared", reason, clearedBy: "user" });
        this.touch(t, { engineRef: null, hasDeliveredConversation: false });
        return this.ok({ threadId: t.card.id, sessionCleared: { threadId: t.card.id, seq: t.lines[t.lines.length - 1]?.seq ?? 0, reason } });
      }
      case "rewind_branch":
      case "switch_branch":
        return runFakeBranchCommand({ activeRun: (t) => this.activeRun(t), append: (t, e) => this.append(t, e as never), admitStart: (t, id) => this.admitStart(t, id), touch: (t, p) => this.touch(t, p), fail: (c, m) => this.fail(c as never, m), ok: (v) => this.ok(v) }, this.world.threads, frame);
      case "settle_thread":
      case "unsettle_thread":
      case "snooze_thread":
      case "unsnooze_thread":
      case "set_auto_settle": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.type === "settle_thread" && frame.expectedLatestRunId) {
          const last = [...t.lines].reverse().find((line) => line.type === "run.started");
          if (!last || last.runId !== frame.expectedLatestRunId) return this.fail("stale_run", "The thread received another run before settlement.");
        }
        // As the host (thread_actions/mod.rs settle / Unsettle): settle marks settledOverride "settled" with its time,
        // unsettle marks it "active" and records when.
        const patch = frame.type === "settle_thread" ? { settledOverride: "settled" as const, settledAt: now, unsettledAt: null }
          : frame.type === "unsettle_thread" ? { settledOverride: "active" as const, settledAt: null, unsettledAt: now }
          : frame.type === "snooze_thread" ? { snoozedUntil: frame.snoozedUntil }
          : frame.type === "unsnooze_thread" ? { snoozedUntil: null, ...(t.card.snoozedUntil ? { lastSnoozeWakeAt: now } : {}) }
          : { autoSettleDisabledAt: frame.enabled ? null : now };
        this.append(t, { type: "thread.changed", ...patch });
        const next = { ...t.card };
        if ("settledOverride" in patch) next.settledOverride = patch.settledOverride;
        if ("unsettledAt" in patch) { if (patch.unsettledAt) next.unsettledAt = patch.unsettledAt; else delete next.unsettledAt; }
        if ("settledAt" in patch) { if (patch.settledAt) next.settledAt = patch.settledAt; else delete next.settledAt; }
        if ("snoozedUntil" in patch) { if (patch.snoozedUntil) next.snoozedUntil = patch.snoozedUntil; else delete next.snoozedUntil; }
        if ("autoSettleDisabledAt" in patch) { if (patch.autoSettleDisabledAt) next.autoSettleDisabledAt = patch.autoSettleDisabledAt; else delete next.autoSettleDisabledAt; }
        if ("lastSnoozeWakeAt" in patch && patch.lastSnoozeWakeAt) next.lastSnoozeWakeAt = patch.lastSnoozeWakeAt;
        t.card = next;
        this.touch(t, {});
        return this.ok({ threadId: t.card.id });
      }
      case "set_thread_parent": {
        const t = this.world.threads[frame.threadId];
        const parent = frame.parentThreadId;
        const lookup = (id: string) => this.world.threads[id]?.card;
        if (!t || t.card.machine?.nodeId !== frame.machine?.nodeId) return this.fail("thread_not_found", "No such thread.");
        if (!isParentRow(t.card)) return this.fail("not_allowed", "This thread cannot be moved.");
        if (parent !== null) {
          const target = lookup(parent);
          if (!target || !canNestThread(t.card, target, lookup, this.fleetSnapshot().machines[0]?.status.machine.nodeId)) return this.fail("not_allowed", "Invalid thread parent.");
        }
        const alreadyRoot = parent === null && t.card.organizedParentThreadId === undefined && !t.card.launchedBy;
        if (!alreadyRoot && t.card.organizedParentThreadId !== parent) {
          this.append(t, { type: "thread.changed", organizedParentThreadId: parent });
          this.touch(t, { organizedParentThreadId: parent });
        }
        return this.ok({ threadId: t.card.id });
      }
      case "pin_thread":
      case "unpin_thread":
      case "reorder_pinned_thread": {
        // v1 Orchestrator.ts:3126-3157: pin keeps an existing pin, unpin clears time and key,
        // reorder sets the key.
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const card = t.card;
        let patch: { pinnedAt?: string | null; pinOrderKey?: string | null; snoozedUntil?: string | null; lastSnoozeWakeAt?: string } | null = null;
        if (frame.type === "pin_thread") {
          if (!card.pinnedAt) patch = frame.orderKey ? { pinnedAt: now, pinOrderKey: frame.orderKey } : { pinnedAt: now };
          if (card.snoozedUntil) patch = { ...patch, snoozedUntil: null, lastSnoozeWakeAt: now };
        } else if (frame.type === "unpin_thread") {
          if (card.pinnedAt || card.pinOrderKey) patch = { pinnedAt: null, pinOrderKey: null };
        } else {
          patch = { pinOrderKey: frame.orderKey };
        }
        if (patch) {
          this.append(t, { type: "thread.changed", ...patch });
          // Cleared fields are omitted from the card (they are optional), never set to undefined.
          const next: ThreadCard = { ...card };
          if ("pinnedAt" in patch) { if (patch.pinnedAt) next.pinnedAt = patch.pinnedAt; else delete next.pinnedAt; }
          if ("pinOrderKey" in patch) { if (patch.pinOrderKey) next.pinOrderKey = patch.pinOrderKey; else delete next.pinOrderKey; }
          if ("snoozedUntil" in patch) { if (patch.snoozedUntil) next.snoozedUntil = patch.snoozedUntil; else delete next.snoozedUntil; }
          if (patch.lastSnoozeWakeAt) next.lastSnoozeWakeAt = patch.lastSnoozeWakeAt;
          t.card = next;
          this.touch(t, {});
        }
        return this.ok({ threadId: t.card.id });
      }
    }
    return this.runStartCommands(frame, now);
  }
}
