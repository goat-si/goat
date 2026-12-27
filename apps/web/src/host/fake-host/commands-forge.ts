import { withoutPersistence } from "@goat2/client/persistence";
// FakeHost layer 6: run() commands for project clones, keybindings, fleet updates, SSH, code join, LAN, tailnet,
// identity, forks, checkpoints, machines and the forge (pull requests, issues, git actions).
import {
effectiveThreadCwd
} from "../threadCwd.ts";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { CheckpointRevertResult,CommandResult,CommandValue,LogLine,ThreadCard } from "../wire.ts";
import { FAKE_KEYBINDINGS_PATH,type FakeThread,type RunFrame } from "./types.ts";
import { fakeHostCounters,line,demoWorkspace } from "./helpers.ts";
import { FakeHostThreadCommands } from "./commands-threads.ts";

export abstract class FakeHostForgeCommands extends FakeHostThreadCommands {

  /** Demo scene "pr-watch": a pull request already linked to a thread, as link_thread_pull_request leaves it. */
  linkDemoPullRequest(threadId: string, summary: import("@goat2/contracts-rs").PullRequestSummary): void {
    const t = this.world.threads[threadId];
    if (!t) return;
    this.linkedPullRequests.set(threadId, [summary]);
    this.projectLinkedPullRequests(t, [summary]);
  }

  /** Like the host's card projection: linked PRs ride on the thread card, and subscribers get card_changed. */
  private projectLinkedPullRequests(
    t: FakeThread,
    list: ReadonlyArray<import("@goat2/contracts-rs").PullRequestSummary>,
  ) {
    const pullRequests = list.map(({ host, repository, number, url, state, title, headBranch, baseBranch, isDraft, updatedAt }) => ({
      host, repository, number, url, state, title, headBranch, baseBranch, isDraft, ...(updatedAt ? { updatedAt } : {}),
    }));
    const { pullRequests: _previous, ...rest } = t.card;
    t.card = rest;
    this.touch(t, pullRequests.length > 0 ? { pullRequests } : {});
  }

  protected runForgeCommands(frame: RunFrame, now: string): Omit<CommandResult, "reqId"> {
    switch (frame.type) {
      case "clone_project":
        return this.projectCloneHandler?.(frame) ?? this.fail("not_available", "Project cloning is unavailable.");
      case "cancel_project_clone":
        return this.cancelProjectCloneHandler?.(frame) ?? this.fail("not_available", "Project cloning is unavailable.");
      case "keybindings_get":
        if (!this.keybindingsServed) return this.fail("not_available", "keyboard shortcuts are not kept by this host");
        return this.ok({ keybindings: [...this.keybindings], keybindingsConfigPath: FAKE_KEYBINDINGS_PATH });
      case "keybindings_save": {
        if (!this.keybindingsServed) return this.fail("not_available", "keyboard shortcuts are not kept by this host");
        // goat2-host keybindings_bounds_error: at most 256 rules, non-blank key/command up to 64, when up to 256.
        const bad = frame.rules.length > 256 || frame.rules.some((rule) =>
          rule.key.trim() === "" || rule.key.length > 64 || rule.command.trim() === "" || rule.command.length > 64 ||
          (rule.when !== undefined && (rule.when.trim() === "" || rule.when.length > 256)));
        if (bad) return { type: "command_result", ok: false, error: { code: "invalid_request", reason: "invalid_params", message: "keybinding outside the bounds", retryable: false } };
        if (frame.ifAbsent === true && this.keybindingsFileExists) {
          return this.ok({ keybindings: [...this.keybindings], keybindingsConfigPath: FAKE_KEYBINDINGS_PATH });
        }
        this.keybindingsFileExists = true;
        this.keybindings = frame.rules.map((rule) => ({ ...rule }));
        const rules = [...this.keybindings];
        // goat2-host pushes keybindings_updated to every local window after the write, after the answer.
        queueMicrotask(() => this.emit({ type: "keybindings_updated", rules }));
        return this.ok({ keybindings: rules, keybindingsConfigPath: FAKE_KEYBINDINGS_PATH });
      }
      // Answered before dispatch (fleet updater / SSH prepare RPCs); unreachable here.
      case "fleet_update_check":
      case "fleet_update_apply":
      case "opencodex_sync":
      case "ssh_host_prepare":
        return this.fail("not_available", "Handled before command dispatch.");
      // Add a machine over SSH needs a real host (~/.ssh, ssh, Pen); only the serveSshConnect() scene answers it.
      case "ssh_hosts_list":
        if (this.sshScene !== null) return this.ok({ sshHosts: { hosts: [...this.sshScene.hosts] } });
        return this.fail("not_available", "Add a machine over SSH needs a real host.");
      case "ssh_connect":
        return this.sshConnect(frame);
      case "ssh_forget":
        return this.fail("not_available", "Add a machine over SSH needs a real host.");
      // The fake host does not advertise botProposals; proposals require a real host.
      case "list_bot_proposals":
      case "resolve_bot_proposal":
        return this.fail("not_available", "Bot proposals need a real host.");
      // A code join needs a real Pen node; only the serveCodeJoin() scene answers.
      case "code_join_start":
        this.codeJoinCalls.push({ ...frame });
        if (this.codeJoinScene === null) return this.fail("not_available", "Joining with a code needs a real host.");
        return this.ok({ codeJoinStarted: { joinId: "JJJJJJJJJJJJJJJJ", code: this.codeJoinScene.code, nodeId: this.codeJoinScene.nodeId } });
      case "code_join_finish": {
        this.codeJoinCalls.push({ ...frame });
        if (this.codeJoinScene === null) return this.fail("not_available", "Joining with a code needs a real host.");
        if (!frame.confirm) return this.ok({ codeJoinResult: { outcome: "cancelled" } });
        const outcome = this.codeJoinScene.outcome;
        if (outcome === "joined" && this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, machines: 2 };
        return this.ok({ codeJoinResult: outcome === "joined" ? { outcome, machines: 2 } : outcome === "failed" ? { outcome, message: "the other machine closed the session" } : { outcome } });
      }
      case "code_join_answer": {
        this.codeJoinCalls.push({ ...frame });
        if (this.codeJoinScene === null) return this.fail("not_available", "Joining with a code needs a real host.");
        const listed = this.codeJoinScene.waiting.some((r) => r.id === frame.id);
        this.codeJoinScene = { ...this.codeJoinScene, waiting: this.codeJoinScene.waiting.filter((r) => r.id !== frame.id) };
        queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        return this.ok({ codeJoinAnswer: { id: frame.id, state: listed ? (frame.accept ? "accepted" : "declined") : "absent" } });
      }
      case "account_join_answer": {
        this.accountJoinCalls.push({ ...frame });
        const listed = this.accountJoinApprovals.some((r) => r.id === frame.id);
        this.accountJoinApprovals = this.accountJoinApprovals.filter((r) => r.id !== frame.id);
        queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        return this.ok({ accountJoinAnswer: { id: frame.id, state: listed ? (frame.accept ? "approved" : "denied") : "absent" } });
      }
      case "machine_invite_create": {
        this.machineInviteCalls.push({ type: frame.type });
        if (this.machineInviteScene === null) return this.fail("not_available", "Machine invites need a real host.");
        if (this.machineInviteScene.createError) return this.fail("invalid_request", this.machineInviteScene.createError);
        const invite = this.machineInviteScene.invite ?? {
          token: "goat2pen1_demoInviteToken987654",
          relay: "https://relay.goat.example",
          expiresAt: "2026-12-10T00:10:00Z",
          command: "curl -fsSL https://dl.goat.example/install.sh | sh -s -- --join goat2pen1_demoInviteToken987654",
          windowsCommand: "irm https://dl.goat.example/install.ps1 | iex; goat2-pen join goat2pen1_demoInviteToken987654",
        };
        return this.ok({ machineInvite: { ...invite } });
      }
      case "machine_join_invite": {
        this.machineInviteCalls.push({ type: frame.type, hasToken: frame.token.length > 0, ...(frame.name ? { name: frame.name } : {}) });
        if (this.machineInviteScene === null) return this.fail("not_available", "Machine invites need a real host.");
        if (this.machineInviteScene.joinError) return this.fail("invalid_request", this.machineInviteScene.joinError);
        const machines = this.machineInviteScene.joinedMachines ?? 2;
        if (this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, machines };
        return this.ok({ machineJoin: { machines } });
      }
      case "lan_lease": {
        this.lanLeaseCalls.push({ leaseId: frame.leaseId, release: frame.release });
        if (this.lanScene === null || this.lanScene.relayOnly) {
          return this.fail("not_available", "This machine does not open connections on this network (relay only).");
        }
        if (frame.release) this.lanScene.leases.delete(frame.leaseId);
        else this.lanScene.leases.add(frame.leaseId);
        queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        return this.ok({ lanConnections: this.lanStatus(this.lanScene) });
      }
      // Tailscale's peer list and the GOAT probes need a real host; only the serveTailnetPeers() scene answers.
      case "tailnet_peers_list":
        if (this.tailnetPeers !== null) {
          return this.ok({ tailnetPeers: { tailscale: this.tailnetPeers.tailscale, peers: this.tailnetPeers.peers.map((peer) => ({ ...peer })) } });
        }
        return this.fail("not_available", "Tailnet machines need a real host.");
      // The owner and machine name live in a real Pen node; only the serveMachineIdentity() scene answers them.
      case "identity_read":
        if (this.machineIdentity !== null) return this.ok({ identity: { ...this.machineIdentity } });
        return this.fail("not_available", "Owner and machine names need a real host.");
      // The Pool's primary computer is kept in the control record of real desktops (W2-Pool Step 3).
      case "pool_primary_set":
        return this.fail("not_available", "The Pool's primary computer needs real desktops.");
      case "identity_set":
        if (this.machineIdentity !== null) {
          this.machineIdentity = {
            ...this.machineIdentity,
            ...(frame.ownerName !== undefined ? { ownerName: frame.ownerName } : {}),
            ...(frame.machineName !== undefined ? { machineName: frame.machineName } : {}),
            needsConfirmation: false,
          };
          return this.ok({ identity: { ...this.machineIdentity } });
        }
        return this.fail("not_available", "Owner and machine names need a real host.");
      case "fork_thread": {
        const source = this.world.threads[frame.threadId];
        if (!source) return this.fail("thread_not_found", "No such thread.");
        if (source.card.sideChatOf) return this.fail("not_allowed", "A side chat cannot be forked.");
        let sliceLines: LogLine[];
        let sourceSeq: number;
        if (frame.runId !== undefined) {
          const endIdx = source.lines.findIndex((l) => l.type === "run.finished" && l.runId === frame.runId);
          const endLine = source.lines[endIdx];
          if (endLine === undefined) {
            const started = source.lines.some((l) => l.type === "run.started" && l.runId === frame.runId);
            if (started) return this.fail("not_allowed", "Cannot fork from an in-progress run.");
            return this.fail("invalid_request", `No completed run ${frame.runId} found in thread.`);
          }
          const prefix = source.lines.slice(0, endIdx + 1);
          const deliveredInputIds = new Set<string>();
          for (const l of prefix) {
            if (l.type === "run.started") for (const id of l.inputIds) deliveredInputIds.add(id);
            else if (l.type === "input.delivered" && l.outcome === "accepted") deliveredInputIds.add(l.inputId);
          }
          sliceLines = prefix.filter((l) => l.type !== "input.accepted" || deliveredInputIds.has(l.inputId));
          sourceSeq = endLine.seq;
        } else {
          sliceLines = [...source.lines];
          sourceSeq = source.lines.at(-1)?.seq ?? 0;
        }
        const forkId = `fork-${++fakeHostCounters.cardSeq}`;
        const title = frame.title?.trim() || source.card.title;
        const baseRoot = source.card.workspace?.root ?? source.card.engine.cwd;
        const workspace = frame.worktree
          ? demoWorkspace(baseRoot, { type: "worktree", baseRef: source.card.workspace?.branch ?? "main" }, forkId)
          : source.card.workspace ?? null;
        const cwd = workspace?.worktreePath ?? effectiveThreadCwd(source.card);
        const lastAssistant = [...sliceLines]
          .reverse()
          .find((l) => l.type === "item.completed" && isKnownTurnItem(l.item) && l.item.type === "assistant_message");
        const latestAnswerExcerpt =
          lastAssistant && lastAssistant.type === "item.completed" && isKnownTurnItem(lastAssistant.item) && lastAssistant.item.type === "assistant_message"
            ? lastAssistant.item.text.slice(0, 140)
            : source.card.latestAnswerExcerpt;
        const forkedFrom = { threadId: source.card.id, epoch: this.world.epoch, seq: sourceSeq, runId: frame.runId ?? null };
        const { effectiveCwd: _effectiveCwd, ...sourceCard } = source.card;
        const forkedCard: ThreadCard = {
          ...sourceCard,
          id: forkId,
          title,
          parent: frame.parent ? { threadId: frame.parent, byItemId: "fork" } : null,
          engine: { ...source.card.engine, modelSelection: withoutPersistence(source.card.engine.modelSelection) },
          ...(cwd === null ? {} : { effectiveCwd: cwd }),
          engineRef: null,
          status: "idle",
          needsYou: null,
          latestAnswerExcerpt,
          archivedAt: null,
          workspace,
          forkedFrom,
          createdAt: now,
          updatedAt: now,
          epoch: this.world.epoch,
          appliedSeq: 1,
          cardSeq: ++fakeHostCounters.cardSeq,
        };
        delete forkedCard.activeRunId;
        delete forkedCard.activeRunStartedAt;
        delete forkedCard.persistencePausedRunId;
        delete forkedCard.pinnedAt;
        delete forkedCard.pinOrderKey;
        const created = line(1, now, { type: "thread.created", kind: forkedCard.kind, title, projectId: forkedCard.projectId, botId: forkedCard.botId, parent: forkedCard.parent, forkedFrom, engine: forkedCard.engine, followUpMode: forkedCard.followUpMode, ...(workspace ? { workspace } : {}) });
        this.world.threads[forkId] = { card: forkedCard, lines: [created] };
        for (const subId of this.cardSubs) this.emit({ type: "card_changed", subId, card: forkedCard });
        return this.ok({ threadId: forkId });
      }
      case "revert_checkpoint": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (this.activeRun(t)) return this.fail("not_allowed", "Stop the current turn before rolling back.");
        if (frame.undo === true) {
          if (frame.turn !== undefined) return this.fail("invalid_request", "Cannot specify turn when undo is true.");
          const saved = this.checkpointUndo.get(frame.threadId);
          if (!saved) return this.fail("invalid_request", "No rollback snapshot available to undo.");
          this.checkpointUndo.delete(frame.threadId);
          const checkpointRevert: CheckpointRevertResult = {
            threadId: frame.threadId,
            restoredFiles: frame.restoreFiles,
            ...(frame.restoreFiles ? { restoredCommit: `undo-from-turn-${saved.turn}` } : {}),
            undoAvailable: false,
          };
          return this.ok({ checkpointRevert });
        }
        if (typeof frame.turn !== "number" || !Number.isInteger(frame.turn) || frame.turn < 0) {
          return this.fail("invalid_request", "turn must be a non-negative integer.");
        }
        if (frame.restoreFiles) this.checkpointUndo.set(frame.threadId, { turn: frame.turn });
        const checkpointRevert: CheckpointRevertResult = {
          threadId: frame.threadId,
          revertedToTurn: frame.turn,
          restoredFiles: frame.restoreFiles,
          ...(frame.restoreFiles ? { restoredCommit: `ckpt-turn-${frame.turn}` } : {}),
          undoAvailable: frame.restoreFiles,
        };
        return this.ok({ checkpointRevert });
      }
      case "merge_back":
        return this.fail("not_available", "Merge back is not available in this demo.");
      case "forget_machine":
      case "trust_machine":
        return this.fail("not_available", "Remote machines are not available in this demo.");
      case "link_thread_pull_request": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const existing = this.linkedPullRequests.get(frame.threadId) ?? [];
        const matches = (entry: import("@goat2/contracts-rs").PullRequestSummary) =>
          entry.host.toLowerCase() === frame.pullRequest.host.toLowerCase() &&
          entry.repository.toLowerCase() === frame.pullRequest.repository.toLowerCase() &&
          entry.number === frame.pullRequest.number;
        const already = existing.find(matches);
        const summary: import("@goat2/contracts-rs").PullRequestSummary = already ?? {
          host: frame.pullRequest.host,
          repository: frame.pullRequest.repository,
          number: frame.pullRequest.number,
          url:
            frame.url ??
            `https://${frame.pullRequest.host}/${frame.pullRequest.repository}/pull/${frame.pullRequest.number}`,
          state: "open",
          title: `PR #${frame.pullRequest.number}`,
          headBranch: t.card.workspace?.branch ?? "main",
          baseBranch: "main",
          isDraft: false,
          updatedAt: now,
          syncedAt: now,
        };
        const next = already ? existing : [...existing, summary];
        this.linkedPullRequests.set(frame.threadId, next);
        this.projectLinkedPullRequests(t, next);
        return this.ok({
          threadPullRequest: {
            pullRequest: next[0] ?? null,
            pullRequests: next,
          },
        });
      }
      case "unlink_thread_pull_request": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const existing = this.linkedPullRequests.get(frame.threadId) ?? [];
        const next = existing.filter(
          (entry) =>
            !(
              entry.host.toLowerCase() === frame.pullRequest.host.toLowerCase() &&
              entry.repository.toLowerCase() === frame.pullRequest.repository.toLowerCase() &&
              entry.number === frame.pullRequest.number
            ),
        );
        this.linkedPullRequests.set(frame.threadId, next);
        this.projectLinkedPullRequests(t, next);
        return this.ok({
          threadPullRequest: {
            pullRequest: next[0] ?? null,
            ...(next.length > 0 ? { pullRequests: next } : {}),
          },
        });
      }
      case "watch_thread_pull_request": {
        // The person's explicit watch: the card's pull request carries watching (execute_10_16.rs WatchThreadPullRequest).
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const same = (pr: { readonly host: string; readonly repository: string; readonly number: number }) =>
          pr.host.toLowerCase() === frame.pullRequest.host.toLowerCase() &&
          pr.repository.toLowerCase() === frame.pullRequest.repository.toLowerCase() &&
          pr.number === frame.pullRequest.number;
        const current = t.card.pullRequests ?? [];
        if (!current.some(same)) return this.fail("invalid_request", "That pull request is not linked to this thread.");
        const pullRequests = current.map((pr) => {
          if (!same(pr)) return pr;
          const { watching: _watching, watchStartedAt: _started, ...rest } = pr;
          return frame.watching ? { ...rest, watching: true, watchStartedAt: now } : rest;
        });
        const { pullRequests: _previous, ...card } = t.card;
        t.card = card;
        this.touch(t, { pullRequests });
        const list = this.linkedPullRequests.get(frame.threadId) ?? [];
        return this.ok({ threadPullRequest: { pullRequest: list[0] ?? null, ...(list.length > 0 ? { pullRequests: list } : {}) } });
      }
      case "thread_pull_request": {
        if (this.linkedPullRequests.has(frame.threadId)) {
          const list = this.linkedPullRequests.get(frame.threadId) ?? [];
          return this.ok({
            threadPullRequest: {
              pullRequest: list[0] ?? null,
              ...(list.length > 0 ? { pullRequests: list } : {}),
            },
          });
        }
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "git_status":
      case "vcs_refresh_upstream":
      case "git_run_action":
      case "git_pull":
      case "git_create_branch":
      case "git_checkout_branch":
      case "git_prepare_pull_request_thread":
      case "git_init":
      case "git_apply_patch":
      case "publish_repository":
      case "git_delete_branch":
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      case "pull_request_list": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        if (scene.error) return { type: "command_result", ok: false, error: scene.error };
        if (scene.cwd && frame.cwd !== scene.cwd) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "failed_precondition",
              reason: "no_repository",
              message: "No git forge remote configured for this workspace.",
              retryable: false,
            },
          };
        }
        if (frame.cursor) return this.fail("not_available", "This list filter is not available in this demo.");
        if (frame.involvement !== "all" && !scene.authoredNumbers && !scene.reviewingNumbers) {
          return this.fail("not_available", "This list filter is not available in this demo.");
        }
        const key = `${scene.host.toLowerCase()}/${scene.repository.toLowerCase()}`;
        let scopeId = this.forgeScopes.get(key);
        if (!scopeId) { scopeId = `fake:${(++fakeHostCounters.forgeScope).toString(16).padStart(8, "0")}`; this.forgeScopes.set(key, scopeId); }
        const query = frame.query?.trim().toLowerCase() ?? "";
        const scopedItems =
          frame.involvement === "authored"
            ? scene.items.filter((item) => scene.authoredNumbers?.includes(item.number) ?? false)
            : frame.involvement === "reviewing"
              ? scene.items.filter((item) => scene.reviewingNumbers?.includes(item.number) ?? false)
              : scene.items;
        const matches = scopedItems.filter((item) => (!query || item.title.toLowerCase().includes(query) || String(item.number).includes(query)) && (frame.state === "all" || item.state === frame.state) && (frame.author === undefined || item.author?.login.toLowerCase() === frame.author.toLowerCase()) && (frame.draft === undefined || item.isDraft === frame.draft));
        return this.ok({ pullRequestList: { scopeId, host: scene.host, repository: scene.repository, items: matches.slice(0, frame.limit), truncated: matches.length > frame.limit, continues: false } });
      }
      case "pull_request_search": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        if (scene.error) return { type: "command_result", ok: false, error: scene.error };
        if (frame.cursor) return this.fail("not_available", "This search page is not available in this demo.");
        const text = frame.query?.trim().toLowerCase() ?? "";
        const relationNumbers = frame.relation === "authored" ? scene.authoredNumbers : frame.relation === "review-requested" ? scene.reviewingNumbers : undefined;
        const matches = scene.items.filter((item) => (!relationNumbers || relationNumbers.includes(item.number)) &&
          (!text || item.title.toLowerCase().includes(text)) && (frame.state === "all" || item.state === frame.state));
        const query = ["is:pr", frame.state === "all" ? "" : `is:${frame.state}`, frame.relation === "all" ? "" : `${frame.relation}:demo`, text ? JSON.stringify(text) : ""].filter(Boolean).join(" ");
        return this.ok({ pullRequestSearch: { scopeId: "fake:search", host: scene.host, query, items: matches.slice(0, frame.limit), truncated: matches.length > frame.limit } });
      }
      case "pull_request_get": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        if (scene.error) return { type: "command_result", ok: false, error: scene.error };
        const item = scene.items.find((pr) => pr.host === frame.pullRequest.host && pr.repository === frame.pullRequest.repository && pr.number === frame.pullRequest.number);
        if (!item) return { type: "command_result", ok: false, error: { code: "not_found", reason: "not_found", message: "Pull request not found.", retryable: false } };
        const detail = frame.includeDetail ? scene.details?.[item.number] : undefined;
        return this.ok({ pullRequest: item, ...(detail ? { pullRequestDetail: detail } : {}) });
      }
      case "pull_request_label_candidates": {
        const scene = this.world.forgePullRequests;
        const candidates = scene?.labels?.[frame.pullRequest.number];
        if (!candidates) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        return this.ok({ pullRequestLabelCandidates: { candidates: [...candidates], truncated: false } });
      }
      case "pull_request_timeline": {
        const scene = this.world.forgePullRequests;
        const timeline = scene?.timelines?.[frame.pullRequest.number];
        if (!timeline) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        return this.ok({ pullRequestTimeline: timeline });
      }
      case "forge_providers":
        if (this.world.forgePullRequests) return this.ok({ forgeProviders: [] });
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      case "pull_request_capabilities": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Capabilities are unavailable in this demo.");
        const editable = scene.baseBranches?.[frame.pullRequest.number] !== undefined;
        const timeline = !!scene.timelines?.[frame.pullRequest.number];
        const viewed = !!scene.viewedFiles?.[frame.pullRequest.number];
        const queueActions: ("enqueue-merge-queue" | "dequeue-merge-queue")[] = scene.details?.[frame.pullRequest.number]?.mergeQueue ? ["enqueue-merge-queue", "dequeue-merge-queue"] : [];
        const assignees = !!scene.assignees;
        const milestone = !!scene.milestones;
        return this.ok({ pullRequestCapabilities: { capabilities: { diff: !!scene.diffs?.[frame.pullRequest.number] || viewed, comment: timeline, ...(timeline ? { deleteComment: true } : {}), actions: ["cancel-workflow-run", "approve-deployment", "reject-deployment", ...(timeline ? ["dismiss-review" as const] : []), "rerun-failed-checks", "rerun-all-checks", "dispatch-workflow", ...queueActions, ...(editable ? ["approve-workflows" as const] : [])], edit: { changeRequest: editable, comment: false, maintainerEdits: editable }, mergeMethods: [], search: false, ...(viewed ? { viewedFiles: "host" as const } : {}), workflowRuns: true, ...(assignees ? { labels: false, assignees: true } : {}), ...(milestone ? { milestone: true } : {}), review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: ["cancel-workflow-run", "approve-deployment", "reject-deployment", ...(timeline ? ["dismiss-review" as const] : []), "rerun-failed-checks", "rerun-all-checks", "dispatch-workflow", ...queueActions, ...(editable ? ["approve-workflows" as const] : [])], editChangeRequest: editable, maintainerEdits: editable, comment: timeline, resolve: false, verdicts: [], requestReviewers: false, ...(assignees ? { assignees: true } : {}), ...(milestone ? { milestone: true } : {}) } } } as unknown as CommandValue);
      }
      case "pull_request_update_comment": {
        const timelines = this.world.forgePullRequests?.timelines;
        const timeline = timelines?.[frame.pullRequest.number];
        const { commentId, kind } = frame.input;
        if (!timelines || !timeline || (kind !== "delete-issue-comment" && kind !== "delete-review-comment")) return this.fail("not_available", "This operation is not available in this demo.");
        const comment = timeline.comments.find((item) => item.id === commentId && item.canEdit === true && item.kind === (kind === "delete-issue-comment" ? "issue-comment" : "review-comment")) ?? (kind === "delete-review-comment" ? timeline.reviewThreads.flatMap((thread) => thread.comments).find((item) => item.id === commentId && item.canEdit === true) : undefined);
        if (!comment) return this.fail("not_available", "Comment is not available in this demo.");
        const reviewThreads = timeline.reviewThreads.map((thread) => ({ ...thread, comments: thread.comments.filter((item) => item.id !== commentId) })).filter((thread) => thread.comments.length > 0);
        timelines[frame.pullRequest.number] = { ...timeline, reviewThreads, comments: timeline.comments.filter((item) => item.id !== commentId), commentCount: Math.max(0, timeline.commentCount - 1) };
        return this.ok({});
      }
      case "pull_request_check_log": {
        if (this.world.forgePullRequests && frame.pullRequest.number === 7704 && frame.checkUrl === "https://github.com/goat-si/goat/actions/runs/91021/job/42") {
          return this.ok({ pullRequestCheckLog: { log: "GitHub returned no log for this job; it concluded failure.\nTest failed\nA snapshot needs updating.\nsrc/PullsScreen.test.tsx:42 failure: Snapshot does not match", detail: null } });
        }
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "issue_get": {
        const issue = this.world.forgePullRequests?.issues?.find((item) => item.host.toLowerCase() === frame.issue.host.toLowerCase() && item.repository.toLowerCase() === frame.issue.repository.toLowerCase() && item.number === frame.issue.number);
        return issue ? this.ok({ issue }) : this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "issue_comments": {
        const scene = this.world.forgePullRequests;
        const issue = scene?.issues?.find((item) => item.number === frame.issue.number && item.host.toLowerCase() === frame.issue.host.toLowerCase() && item.repository.toLowerCase() === frame.issue.repository.toLowerCase());
        const comments = scene?.issueComments?.[frame.issue.number];
        if (!issue || !comments || (frame.page !== 0 && frame.page !== 1)) return this.fail("not_available", "Issue comments are not available in this demo.");
        return this.ok({ issueComments: comments });
      }
      case "issue_search": {
        const scene = this.world.forgePullRequests;
        if (!scene?.issues || (scene.cwd && scene.cwd !== frame.cwd)) return this.fail("not_available", "Issue search is not available in this demo.");
        const input = frame.input;
        if (input.createdSince && (input.expectedAccountId !== "demo-viewer" || input.expectedHost?.toLowerCase() !== scene.host.toLowerCase() || input.expectedRepository?.toLowerCase() !== scene.repository.toLowerCase())) return this.fail("not_allowed", "The signed-in account or repository changed.");
        const items = scene.issues.filter((issue) => input.createdSince ? Date.parse(this.demoIssueCreationTimes.get(issue.number) ?? "") >= Date.parse(input.createdSince) : issue.state === input.state && (!input.query || `${issue.title} ${issue.body}`.toLowerCase().includes(input.query.toLowerCase())) && input.labels.every((label) => issue.labels.some((item) => item.name.toLowerCase() === label.toLowerCase())) && (!input.assignedToMe || issue.assignees.some((item) => item.login === "jun")));
        if (input.createdSince) items.sort((a, b) => Date.parse(this.demoIssueCreationTimes.get(b.number) ?? "") - Date.parse(this.demoIssueCreationTimes.get(a.number) ?? ""));
        const start = (input.page - 1) * 30 + (input.offset ?? 0);
        const rows = items.slice(start, input.page * 30).map(({ body: _body, bodyTruncated: _truncated, ...item }) => ({ ...item, updatedAt: this.opts.now() }));
        const hasMore = items.length > input.page * 30;
        return this.ok({ issueSearch: { items: rows, hasMore, incomplete: !!input.createdSince && rows.length === 0, ...(hasMore ? { nextPage: input.page + 1 } : {}) } });
      }
      case "issue_write": {
        const scene = this.world.forgePullRequests;
        if (!scene?.issues || frame.issue.host.toLowerCase() !== scene.host.toLowerCase() || frame.issue.repository.toLowerCase() !== scene.repository.toLowerCase()) return this.fail("not_available", "This repository is unavailable in the demo.");
        const input = frame.input;
        if (input.kind === "capabilities") return this.ok({ issueWrite: { kind: "capabilities", accountId: "demo-viewer", create: true, comment: true, update: true, close: true, reopen: true, metadata: true } });
        if (frame.expectedAccountId !== "demo-viewer") return this.fail("not_allowed", "The signed-in account changed.");
        if (input.kind === "candidates") return this.ok({ issueWrite: { kind: "candidates", labels: ["bug", "providers"].filter((name) => !input.query || name.includes(input.query.toLowerCase())), assignees: ["jun"].filter((name) => !input.query || name.includes(input.query.toLowerCase())), truncated: false } });
        if (input.kind === "create") {
          const number = Math.max(0, ...scene.issues.map((issue) => issue.number)) + 1;
          const url = `https://${scene.host}/${scene.repository}/issues/${number}`;
          scene.issues.push({ host: scene.host, repository: scene.repository, number, url, title: input.title, body: input.body, state: "open", stateReason: null, commentCount: 0, author: null, labels: (input.labels ?? []).map((name) => ({ name, color: "6688aa" })), assignees: (input.assignees ?? []).map((login) => ({ login, name: null, avatarUrl: null })) });
          // Reconciliation compares with the real UI attempt clock, even in a frozen demo scene.
          this.demoIssueCreationTimes.set(number, new Date().toISOString());
          if (scene.issueComments) scene.issueComments[number] = { items: [], hasOlder: false, page: 1 };
          return this.ok({ issueWrite: { kind: "created", number, url } });
        }
        const index = scene.issues.findIndex((issue) => issue.number === frame.issue.number);
        const issue = scene.issues[index];
        if (!issue) return this.fail("not_available", "This issue is unavailable in the demo.");
        if (input.kind === "comment") {
          scene.issues[index] = { ...issue, commentCount: issue.commentCount + 1 };
          const current = scene.issueComments?.[issue.number];
          if (current && scene.issueComments) {
            const id = Math.max(0, ...current.items.map((item) => item.id)) + 1;
            const items = [...current.items, { id, url: `${issue.url}#issuecomment-${id}`, body: input.body, createdAt: this.opts.now(), author: { login: "jun", name: null, avatarUrl: null } }];
            scene.issueComments[issue.number] = { ...current, items: items.slice(-20), hasOlder: current.hasOlder || items.length > 20 };
          }
        }
        if (input.kind === "state") scene.issues[index] = { ...issue, state: input.state, stateReason: input.stateReason ?? null };
        if (input.kind === "update") scene.issues[index] = { ...issue, ...(input.title === undefined ? {} : { title: input.title }), ...(input.body === undefined ? {} : { body: input.body }), ...(input.labels === undefined ? {} : { labels: input.labels.map((name) => ({ name, color: "6688aa" })) }), ...(input.assignees === undefined ? {} : { assignees: input.assignees.map((login) => ({ login, name: null, avatarUrl: null })) }) };
        return this.ok({ issueWrite: { kind: "applied" } });
      }
      case "pull_request_workflow_runs": {
        if (!this.world.forgePullRequests) return this.fail("not_available", "Forge is not available in this demo.");
        if (frame.includeWorkflows) return this.ok({ pullRequestWorkflowRuns: { runs: [], jobs: [], truncated: false, workflows: [{ id: 11, name: "Deploy", inputs: [{ name: "target", description: "Target", type: "choice", required: true, options: ["staging", "production"] }, { name: "dry_run", description: "Dry run", type: "boolean", required: false, defaultValue: "false" }] }] } });
        return this.ok({ pullRequestWorkflowRuns: frame.runId === undefined ? { runs: [{ id: 1, name: "CI", runNumber: 42, attempt: 1, status: "in_progress", conclusion: null, event: "pull_request", startedAt: "2026-12-07T10:00:00Z", updatedAt: "2026-12-07T10:03:00Z", url: `https://${frame.pullRequest.host}/${frame.pullRequest.repository}/actions/runs/1` }], jobs: [], truncated: false } : { runs: [], truncated: false, jobs: [{ id: 2, name: "Build and test", status: "in_progress", conclusion: null, startedAt: "2026-12-07T10:00:00Z", completedAt: null }] } });
      }
      case "pull_request_deployments": {
        const headSha = this.world.forgePullRequests?.details?.[frame.pullRequest.number]?.headSha;
        if (!headSha) return this.fail("not_available", "Forge is not available in this demo.");
        return this.ok({ pullRequestDeployments: { headSha, deployments: [{ id: 101, environment: "preview", state: "success", environmentUrl: "https://example.com/preview" }], pendingReviews: this.reviewedDeployments.has(frame.pullRequest.number) ? [] : [{ runId: 1, environments: [{ id: 42, name: "production" }], canApprove: true }], truncated: false } });
      }
      case "pull_request_run_action": {
        if (this.world.forgePullRequests && frame.input.action === "dispatch-workflow" && frame.input.workflowId === 11 && frame.input.headSha === this.world.forgePullRequests.details?.[frame.pullRequest.number]?.headSha) return this.ok({});
        if ((frame.input.action === "approve-deployment" || frame.input.action === "reject-deployment") && frame.input.headSha && this.world.forgePullRequests?.details?.[frame.pullRequest.number]?.headSha === frame.input.headSha && frame.input.runId === 1 && frame.input.environmentIds?.length === 1 && frame.input.environmentIds[0] === 42) { this.reviewedDeployments.add(frame.pullRequest.number); return this.ok({}); }
        if (this.world.forgePullRequests && frame.input.action === "cancel-workflow-run" && frame.input.runId === 1) return this.ok({});
        if (frame.input.action === "dismiss-review") {
          const timelines = this.world.forgePullRequests?.timelines;
          const timeline = timelines?.[frame.pullRequest.number];
          if (!timelines || !timeline || !frame.input.reviewId || !frame.input.message?.trim() || frame.input.message.length > 1024) return this.fail("not_available", "This operation is not available in this demo.");
          const review = timeline.comments.find((item) => item.id === frame.input.reviewId && item.kind === "review" && (item.reviewState === "APPROVED" || item.reviewState === "CHANGES_REQUESTED"));
          if (!review) return this.fail("not_available", "Review is not available in this demo.");
          timelines[frame.pullRequest.number] = { ...timeline, comments: timeline.comments.map((item) => item.id === review.id ? { ...item, reviewState: "DISMISSED" } : item) };
          return this.ok({});
        }
        if ((frame.input.action === "rerun-all-checks" || frame.input.action === "rerun-failed-checks") && frame.input.headSha && this.world.forgePullRequests?.details?.[frame.pullRequest.number]?.headSha === frame.input.headSha) return this.ok({});
        if ((frame.input.action === "enqueue-merge-queue" || frame.input.action === "dequeue-merge-queue") && frame.input.headSha) {
          const details = this.world.forgePullRequests?.details;
          const detail = details?.[frame.pullRequest.number];
          if (details && detail?.mergeQueue?.enabled && detail.headSha === frame.input.headSha) {
            const queue = detail.mergeQueue;
            const enqueue = frame.input.action === "enqueue-merge-queue";
            if ((enqueue && !queue.autoMergeAllowed && queue.entryState === null) || (!enqueue && queue.entryState !== null)) {
              details[frame.pullRequest.number] = { ...detail, mergeQueue: { ...queue, entryState: enqueue ? "QUEUED" : null } };
              return this.ok({});
            }
          }
        }

        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "pull_request_viewed_files": {
        const viewed = this.world.forgePullRequests?.viewedFiles?.[frame.pullRequest.number];
        if (!viewed) return this.fail("not_available", "Viewed files are unavailable in this demo.");
        return this.ok({ pullRequestViewedFiles: viewed });
      }
      case "pull_request_set_file_viewed": {
        const views = this.world.forgePullRequests?.viewedFiles;
        const viewed = views?.[frame.pullRequest.number];
        if (!views || !viewed || !viewed.files.some((file) => file.path === frame.input.path)) return this.fail("not_available", "File is unavailable in this demo.");
        views[frame.pullRequest.number] = { ...viewed, files: viewed.files.map((file) => file.path === frame.input.path ? { ...file, state: frame.input.viewed ? "viewed" : "unviewed" } : file) };
        return this.ok({});
      }
      case "pull_request_diff": {
        const diff = this.world.forgePullRequests?.diffs?.[frame.pullRequest.number];
        if (!diff) return this.fail("not_available", "Diff is unavailable in this demo.");
        return this.ok({ pullRequestDiff: diff });
      }
      case "pull_request_base_candidates": {
        const candidates = this.world.forgePullRequests?.baseBranches?.[frame.pullRequest.number];
        if (!candidates) return this.fail("not_available", "Base branches are unavailable in this demo.");
        return this.ok({ pullRequestBaseCandidates: candidates });
      }
      case "pull_request_update": {
        const scene = this.world.forgePullRequests;
        const details = scene?.details;
        const detail = details?.[frame.pullRequest.number];
        const index = scene?.items.findIndex((item) => item.host === frame.pullRequest.host && item.repository === frame.pullRequest.repository && item.number === frame.pullRequest.number) ?? -1;
        if (!scene || !details || !detail || index < 0 || !scene.baseBranches?.[frame.pullRequest.number]) return this.fail("not_available", "Pull request editing is unavailable in this demo.");
        if (frame.input.baseRefName !== undefined) {
          if (!scene.baseBranches[frame.pullRequest.number]?.includes(frame.input.baseRefName)) return this.fail("invalid_request", "Unknown base branch.");
          const summary = { ...detail.summary, baseBranch: frame.input.baseRefName };
          scene.items[index] = summary;
          details[frame.pullRequest.number] = { ...detail, summary };
        } else if (frame.input.maintainerCanModify !== undefined && detail.canEditMaintainerEdits) {
          details[frame.pullRequest.number] = { ...detail, maintainerCanModify: frame.input.maintainerCanModify };
        } else return this.fail("not_available", "This edit is unavailable in the demo.");
        return this.ok({});
      }
      case "forge_github_app":
        return this.ok({
          forgeGithubApp: {
            configured: false,
            unavailableReason: "GitHub App sign-in is not available in this demo.",
            hosts: [],
          },
        });
      case "thread_pull_request":
      case "pull_request_comment":
      case "pull_request_submit_review":
      case "pull_request_reply_thread":
      case "pull_request_set_thread_resolution":
      case "pull_request_set_reaction":
      case "pull_request_request_reviewers":
      case "pull_request_set_labels":
      case "pull_request_set_assignees":
      case "pull_request_assignee_candidates":
      case "pull_request_milestone_candidates":
      case "pull_request_set_milestone":
      case "pull_request_reviewer_candidates":
      case "pull_request_diff_file_contents":
      case "pull_request_linked_threads":
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      case "list_webhook_deliveries":
      case "test_webhook_task":
      case "replay_webhook_delivery":
      case "rotate_webhook_token":
      case "rotate_scheduled_task_webhook_token":
        return this.fail("not_available", "Scheduled tasks are not available on the demo host.");
      case "board_action":
        throw new Error("Board actions must be handled by the connection dispatcher");
      case "external_job_mark_read":
      case "external_job_stop_running":
      case "external_job_archive":
        return this.fail("not_available", "This demo host keeps no external jobs.");
      case "project_server_list":
      case "project_server_logs":
      case "project_server_action":
      case "project_server_set_keep_running":
      case "project_server_stop_all":
        return this.fail("not_available", "Project servers are not available on the demo host.");
      case "orchestration_change":
        return this.changeOrchestration(frame.request, now);
      case "delete_attachment_upload":
        if (this.uploadScene) {
          for (const [token, entry] of this.uploads.entries()) {
            if (entry.attachmentId === frame.attachmentId && entry.draft) {
              this.uploads.delete(token);
              return this.ok({});
            }
          }
          return this.unavailable("attachment_not_found", "not_found", "Attachment upload not found.");
        }
        return this.fail("not_available", "Attachment uploads are not available in this demo.");
    }
    return this.runThreadCommands(frame, now);
  }
}
