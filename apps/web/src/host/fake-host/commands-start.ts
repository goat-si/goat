import { withoutPersistence } from "@goat2/client/persistence";
// FakeHost layer 4: run() commands for starting threads, bots, turn items, providers, settings, MCP servers,
// global skills, memory, scheduled tasks, secrets and Dev import. The last link of run()'s switch: exhaustive.
import { effectiveThreadCwd } from "../threadCwd.ts";
import type { BotChannelOp, BotChannelResult, ChannelConnectionConfig, ChannelLinkedUserView, ChannelPlatform, ChannelScopeOption, ManagedSecretEntry } from "@goat2/contracts-rs";
import { DEFAULT_FAKE_DESKTOP_APPS } from "../composerCatalogRpc.ts";
import type {
BotProfile,CommandResult,DevImportReport,McpSecretSlot,McpServerConfig
} from "../wire.ts";
import { type FakeThread,type RunFrame } from "./types.ts";
import { fakeHostCounters,blankCard,demoWorkspace } from "./helpers.ts";
import { FakeHostFeeds } from "./feeds.ts";

/** The frame types runStartCommands answers. */
export type StartCommandType =
  | "start_thread" | "create_bot" | "update_bot" | "archive_bot" | "restore_bot" | "bot_chat_tab" | "delete_bot" | "reset_bot_memory" | "get_turn_item"
  | "refresh_providers" | "provider_install_start" | "provider_install_cancel" | "provider_auth_respond"
  | "update_provider" | "provider_install_remove" | "provider_auth_complete" | "uninstall_acp_registry_managed_binary"
  | "provider_auth_start" | "provider_auth_cancel" | "provider_auth_logout" | "accept_acp_registry_url_auth"
  | "search_acp_registry" | "prepare_acp_registry_agent" | "list_acp_registry_sessions" | "set_provider_instance" | "delete_provider_instance"
  | "update_settings" | "upsert_mcp_server" | "remove_mcp_server" | "patch_mcp_server" | "rescan_global_skills"
  | "remove_global_skill" | "answer_secret_request" | "get_machine_new_thread_options" | "retry_thread"
  | "approve_worktree_script" | "change_thread_workspace" | "handoff_worktree" | "create_asset_url"
  | "native_app_icon_url" | "surface_icon_url" | "mcp_app_request" | "handoff_take_over" | "mark_read" | "list_bot_notes"
  | "write_bot_notes" | "work_stall_wait" | "work_stall_stop" | "list_bot_work" | "stop_computer_use"
  | "resume_computer_use" | "memory_list_files" | "memory_read_file" | "memory_write_file" | "memory_search"
  | "memory_forget" | "memory_sync_now" | "memory_compact" | "memory_rebuild_index" | "memory_dream_now"
  | "memory_cancel_dream" | "memory_dream_pending" | "memory_dream_resolve" | "memory_turn_receipt"
  | "memory_approve_pending_l1" | "memory_reject_pending_l1" | "memory_list_history_runs" | "memory_revert_run"
  | "memory_semantic_action" | "memory_effective_prompt" | "memory_remove_file" | "list_scheduled_tasks"
  | "memory_external_sources" | "memory_external_source_add" | "memory_external_source_refresh" | "memory_external_source_remove"
  | "create_scheduled_task" | "update_scheduled_task" | "delete_scheduled_task" | "run_scheduled_task"
  | "list_secrets" | "create_secret" | "rotate_secret" | "revoke_secret" | "slack_channel" | "bot_channel" | "proactive_action" | "import_from_dev"
  | "dismiss_dev_import_offer" | "import_goat1_threads";

export abstract class FakeHostStartCommands extends FakeHostFeeds {

  protected runStartCommands(frame: Extract<RunFrame, { type: StartCommandType }>, now: string): Omit<CommandResult, "reqId"> {
    switch (frame.type) {
      case "start_thread": {
        if (frame.attachments?.length && !this.uploadScene) return this.fail("not_available", "Attachments on a new thread are not available in this demo.");
        if (frame.machine && frame.machine.nodeId !== "demo-local") return this.fail("not_available", "This machine is not available in the demo.");
        const id = `t-${frame.clientRequestId}`;
        const main = frame.sideChatOf ? this.world.threads[frame.sideChatOf]?.card : undefined;
        if (frame.sideChatOf && !main) return this.fail("thread_not_found", "No such main thread.");
        if (main && (main.sideChatOf || frame.kind !== "user" || frame.parent || frame.botId)) return this.fail("not_allowed", "A side chat must be an independent user thread beside a main thread.");
        if (main?.archivedAt) return this.fail("not_allowed", "Unarchive the main thread before opening a new side chat.");
        const modelSelection = frame.modelSelection ?? (main && withoutPersistence(main.engine.modelSelection));
        if (!modelSelection) return this.fail("invalid_request", "modelSelection is required");
        // C5-22 / P5-W (goat2 0f9c7ad): the project the thread belongs to; its folder unless a cwd is given.
        const project = frame.projectId === undefined ? undefined : this.liveProjects().find((p) => p.id === frame.projectId);
        if (frame.projectId !== undefined && project === undefined) return { type: "command_result", ok: false, error: { code: "not_found", reason: "project_not_found", message: "No such project.", retryable: false } };
        if (project?.archivedAt) return { type: "command_result", ok: false, error: { code: "failed_precondition", reason: "project_archived", message: "This project is archived.", retryable: false } };
        const card = blankCard(id, frame.kind, frame.title ?? (main ? `Side chat: ${main.title}` : "New thread"), now, { botId: frame.botId ?? null, parent: frame.parent ? { threadId: frame.parent, byItemId: "user" } : null, model: modelSelection.model, cwd: frame.cwd ?? project?.workspaceRoot ?? main?.engine.cwd ?? "~" });
        if (project) card.projectId = project.id;
        if (main) card.sideChatOf = main.id;
        const parentMode = this.opts.planModeEnabled && frame.kind === "worker" && frame.parent ? this.world.threads[frame.parent]?.card.interactionMode : undefined;
        if (parentMode === "plan" && frame.interactionMode === "default") return this.fail("not_allowed", "a Plan parent cannot start a Default child");
        const mode = frame.interactionMode ?? (parentMode === "plan" ? "plan" : "default");
        if (mode === "plan") {
          let providers = this.lastProviders;
          if (providers.length === 0 && this.world.providers) this.world.providers.onList((list) => { providers = list; })();
          const support = providers.find((p) => p.instanceId === modelSelection.instanceId)?.planMode;
          if (!support?.supported) return this.fail("not_allowed", support?.reason ?? "the selected provider does not support Plan mode");
        }
        card.engine = { ...card.engine, providerInstanceId: modelSelection.instanceId, modelSelection, runtimeMode: frame.runtimeMode ?? main?.engine.runtimeMode ?? card.engine.runtimeMode, interactionMode: mode };
        card.interactionMode = mode;
        if (frame.workspaceStrategy !== undefined) {
          // Without a cwd the host prepares in the main thread's folder (side chat) or its default folder (commands.rs).
          card.workspace = demoWorkspace(card.engine.cwd, frame.workspaceStrategy, id);
          const resolved = effectiveThreadCwd({ ...card, effectiveCwd: undefined });
          if (resolved) card.effectiveCwd = resolved;
          else delete card.effectiveCwd;
        }
        const t: FakeThread = { card, lines: [] };
        this.world.threads[id] = t;
        this.append(t, { type: "thread.created", kind: frame.kind, title: card.title, projectId: project?.id ?? null, botId: card.botId, parent: card.parent, ...(main ? { sideChatOf: main.id } : {}), engine: card.engine, followUpMode: card.followUpMode });
        const unbound = this.bindUploads(id, frame.attachments);
        if (unbound) { delete this.world.threads[id]; return unbound; }
        if (frame.text || frame.attachments?.length) {
          const inputId = `in-${frame.clientRequestId}`;
          this.append(t, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: frame.text ?? "", clientRequestId: frame.clientRequestId, ...(frame.attachments?.length ? { attachments: frame.attachments.map(({ blob, ...attachment }) => ({ ...attachment, ...(blob == null ? {} : { blob }) })) } : {}), ...(frame.contextRecords?.length ? { contextRecords: frame.contextRecords } : {}) });
          this.startDemoRun(t, [inputId]);
        } else this.touch(t, {});
        return this.ok({ threadId: id });
      }
      case "create_bot": {
        const botId = `bot-${frame.clientRequestId}`;
        const threadId = `t-${botId}`;
        const card = blankCard(threadId, "bot", frame.name, now, { botId, parent: null, model: frame.modelSelection.model, cwd: "~" });
        const t: FakeThread = { card, lines: [] };
        this.world.threads[threadId] = t;
        const bot: BotProfile = { botId, name: frame.name, purpose: frame.purpose, face: frame.face, role: "member", sessionThreadId: threadId, defaultModelSelection: frame.modelSelection };
        this.world.bots.push(bot);
        this.append(t, { type: "thread.created", kind: "bot", title: frame.name, projectId: null, botId, parent: null, engine: card.engine, followUpMode: "followup" });
        this.touch(t, {});
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId, threadId });
      }
      case "update_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = this.world.bots[i];
        if (prev === undefined) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        const bot: BotProfile = {
          ...prev,
          ...(frame.name !== undefined ? { name: frame.name } : {}),
          ...(frame.purpose !== undefined ? { purpose: frame.purpose } : {}),
          ...(frame.face !== undefined ? { face: frame.face } : {}),
          ...(frame.defaultModelSelection !== undefined ? { defaultModelSelection: frame.defaultModelSelection } : {}),
          ...(frame.runtimeMode !== undefined ? { runtimeMode: frame.runtimeMode } : {}),
          ...(frame.finalConfirm !== undefined ? { finalConfirm: frame.finalConfirm } : {}),
          ...(frame.instructions !== undefined ? { instructions: frame.instructions } : {}),
        };
        this.world.bots[i] = bot;
        if (frame.runtimeMode !== undefined) {
          const t = this.world.threads[bot.sessionThreadId];
          if (t) {
            this.append(t, { type: "thread.changed", runtimeMode: frame.runtimeMode });
            this.touch(t, { engine: { ...t.card.engine, runtimeMode: frame.runtimeMode } });
          }
        }
        if (frame.defaultModelSelection !== undefined) {
          const t = this.world.threads[bot.sessionThreadId];
          if (t) {
            const providerChanged = t.card.engine.providerInstanceId !== frame.defaultModelSelection.instanceId;
            this.append(t, { type: "thread.changed", modelSelection: frame.defaultModelSelection });
            this.touch(t, {
              engine: {
                ...t.card.engine,
                providerInstanceId: frame.defaultModelSelection.instanceId,
                modelSelection: frame.defaultModelSelection,
              },
              ...(providerChanged ? { engineRef: null } : {}),
            });
          }
        }
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, bot });
      }
      case "archive_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        if (prev.role === "main") return this.fail("not_allowed", "The main bot cannot be archived.");
        const bot: BotProfile = prev.archivedAt ? prev : { ...prev, archivedAt: now };
        this.world.bots[i] = bot;
        const t = this.world.threads[bot.sessionThreadId];
        if (t && !t.card.archivedAt) this.touch(t, { archivedAt: now });
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, threadId: bot.sessionThreadId, bot });
      }
      case "restore_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        const { archivedAt: _archived, ...rest } = prev;
        const bot: BotProfile = rest;
        this.world.bots[i] = bot;
        const t = this.world.threads[bot.sessionThreadId];
        if (t && t.card.archivedAt) this.touch(t, { archivedAt: null });
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, threadId: bot.sessionThreadId, bot });
      }
      case "bot_chat_tab": {
        // As the real host (crates/goat2-host-core/src/bot/chat_tabs.rs, #4246).
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        if (prev.archivedAt) return this.fail("not_allowed", "this bot is archived; restore it before changing its chats");
        const tabs = [...(prev.chatTabs ?? [])];
        const action = frame.action;
        let threadId: string;
        if (action.op === "open") {
          const selection = action.modelSelection ?? prev.defaultModelSelection;
          threadId = `t-${prev.botId}-${frame.clientRequestId}`;
          const title = action.title?.trim() || prev.name;
          const card = blankCard(threadId, "bot", title, now, { botId: prev.botId, parent: null, model: selection.model, cwd: "~" });
          if (frame.machine) card.machine = frame.machine;
          card.engine = { ...card.engine, providerInstanceId: selection.instanceId, modelSelection: selection };
          const t: FakeThread = { card, lines: [] };
          this.world.threads[threadId] = t;
          this.append(t, { type: "thread.created", kind: "bot", title, projectId: null, botId: prev.botId, parent: null, engine: card.engine, followUpMode: "followup" });
          this.touch(t, {});
          tabs.push({ threadId });
        } else if (action.op === "close") {
          if (action.threadId === prev.sessionThreadId) return this.fail("not_allowed", "the bot's first chat cannot be closed");
          const at = tabs.findIndex((t) => t.threadId === action.threadId);
          if (at < 0) return this.fail("thread_not_found", "not one of this bot's chats");
          tabs[at] = { threadId: action.threadId, closedAt: tabs[at]?.closedAt ?? now };
          threadId = action.threadId;
        } else {
          const closed = tabs.flatMap((t, at) => (t.closedAt ? [{ threadId: t.threadId, closedAt: t.closedAt, at }] : [])).sort((a, b) => (a.closedAt < b.closedAt ? -1 : a.closedAt > b.closedAt ? 1 : a.at - b.at));
          const target = action.threadId ?? closed.at(-1)?.threadId;
          const at = target ? tabs.findIndex((t) => t.threadId === target) : -1;
          if (!target || at < 0) return this.fail("thread_not_found", "this bot has no closed chat to reopen");
          tabs[at] = { threadId: target };
          threadId = target;
        }
        const bot: BotProfile = { ...prev, chatTabs: tabs };
        this.world.bots[i] = bot;
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, threadId, bot });
      }
      case "delete_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        if (prev.role === "main") return this.fail("not_allowed", "The main bot cannot be deleted.");
        if (!prev.archivedAt) return this.fail("not_allowed", "Archive the bot before deleting it.");
        this.world.bots.splice(i, 1);
        const t = this.world.threads[prev.sessionThreadId];
        if (t) {
          delete this.world.threads[prev.sessionThreadId];
          const cardSeq = ++fakeHostCounters.cardSeq;
          for (const sub of this.cardSubs) this.emit({ type: "card_removed", subId: sub, threadId: prev.sessionThreadId, cardSeq });
        }
        for (const sub of this.cardSubs) this.emit({ type: "bot_removed", subId: sub, botId: prev.botId });
        return this.ok({ botId: prev.botId, threadId: prev.sessionThreadId });
      }
      case "reset_bot_memory": {
        const bot = this.world.bots.find((b) => b.botId === frame.botId);
        if (!bot) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        const removedFiles = this.memory?.resetBotMemory(bot.botId) ?? [];
        return this.ok({
          botId: bot.botId,
          botMemoryReset: {
            botId: bot.botId,
            removedFiles,
            removedCount: removedFiles.length,
            scrubbedHistoryEntries: 0,
            sessionsInvalidated: 1,
          },
        });
      }
      case "get_turn_item": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        // As the real host (C5-27, lane E goat2 ad93259): with runId exactly that run's item.completed of the id, else the
        // newest; an engine may reuse an item id in later runs.
        const copies = t.lines.flatMap((l) => (l.type === "item.completed" && l.item.id === frame.itemId && (frame.runId === undefined || l.runId === frame.runId) ? [l.item] : []));
        const runningMatch = t.running?.find((r) => r.item.id === frame.itemId && (frame.runId === undefined || r.item.runId === frame.runId))?.item;
        const item = copies.at(-1) ?? runningMatch;
        if (!item && frame.runId !== undefined) return this.unavailable("request_not_found", "not_found", "That run has no such item.");
        if (!item) return this.unavailable("item_not_found", "not_found", "No such item.");
        // As the real host: an omitted output it cannot read back (no engine detail) is not available.
        if ((item as { outputOmitted?: boolean }).outputOmitted === true && t.details?.[item.id] === undefined) {
          return this.fail("not_available", "this item has no engine locator");
        }
        const subagentActivity = t.subagentActivities?.[item.id];
        return this.ok({
          threadId: t.card.id,
          turnItem: t.details?.[item.id] ?? item,
          ...(subagentActivity ? { subagentActivity } : {}),
        });
      }
      // The demo host keeps no read state (the real host stores lastReadSeq in ui-state.json),
      // so mark_read is refused like the other commands it does not serve.
      case "refresh_providers":
      case "provider_install_start":
      case "provider_install_cancel":
      case "provider_auth_respond":
      case "update_provider":
      case "provider_install_remove":
      case "provider_auth_complete":
      case "uninstall_acp_registry_managed_binary":
      case "provider_auth_start":
      case "provider_auth_cancel":
      case "provider_auth_logout":
      case "accept_acp_registry_url_auth":
      case "search_acp_registry":
      case "prepare_acp_registry_agent":
      case "list_acp_registry_sessions":
      case "set_provider_instance": {
        if (frame.type === "set_provider_instance") this.deletedProviders.delete(frame.instanceId);
        // Provider scenes answer from fakeProviders.ts; without a provider world the demo host says it does not serve them.
        const outcome = this.world.providers?.run(frame);
        if (!outcome) return this.unavailable("fake_host_unsupported", "unavailable", `The demo host does not serve ${frame.type}.`);
        return outcome.ok ? this.ok(outcome.value) : { type: "command_result", ok: false, error: outcome.error };
      }
      case "delete_provider_instance": {
        if (!this.world.providers) return this.unavailable("fake_host_unsupported", "unavailable", `The demo host does not serve ${frame.type}.`);
        if (!/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(frame.instanceId)) {
          return { type: "command_result", ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)", retryable: false } };
        }
        let current = this.lastProviders;
        if (current.length === 0) {
          this.world.providers.onList((list) => { current = list; })();
        }
        const existing = current.find((e) => e.instanceId === frame.instanceId && !this.deletedProviders.has(e.instanceId));
        if (!existing) {
          return { type: "command_result", ok: false, error: { code: "not_found", reason: "provider_not_found", message: `No provider instance ${frame.instanceId}.`, retryable: false } };
        }
        if (existing.driver !== "acpRegistry" && existing.instanceId === existing.driver) {
          return { type: "command_result", ok: false, error: { code: "invalid_request", reason: "invalid_request", message: `The built-in ${existing.driver} provider cannot be deleted. Disable it instead.`, retryable: false } };
        }
        this.deletedProviders.add(frame.instanceId);
        for (const emitList of this.providerSubEmitters.values()) emitList(current);
        return this.ok({});
      }
      case "update_settings": {
        // Instructions are trimmed and at most 4096 UTF-16 units after trimming (JS length counts UTF-16 units);
        // when they are not, nothing in this frame applies, as on the real host. The reply differs: the real host's
        // decode refuses the frame with a bad_frame error (no reqId), the demo answers a command_result error.
        const instructions = frame.threadTitleInstructions?.trim();
        if (instructions !== undefined && instructions.length > 4096) return this.fail("invalid_request", "invalid client frame");
        if (frame.goatBotAlerts) this.settings = { ...this.settings, goatBotAlerts: frame.goatBotAlerts };
        if (frame.notifications !== undefined) this.settings = { ...this.settings, notifications: frame.notifications };
        if (frame.newWorktreesStartFromOrigin !== undefined) this.settings = { ...this.settings, newWorktreesStartFromOrigin: frame.newWorktreesStartFromOrigin };
        if (frame.textGenerationModelSelection !== undefined) this.settings = { ...this.settings, textGenerationModelSelection: frame.textGenerationModelSelection };
        if (frame.sourceControlWritingStyle !== undefined) this.settings = { ...this.settings, sourceControlWritingStyle: frame.sourceControlWritingStyle };
        if (frame.githubAccountChoices !== undefined) this.settings = { ...this.settings, githubAccountChoices: frame.githubAccountChoices };
        if (frame.pullRequestWatchPolicy !== undefined) this.settings = { ...this.settings, pullRequestWatchPolicy: frame.pullRequestWatchPolicy };
        if (frame.remoteLiveAccess !== undefined) this.settings = { ...this.settings, remoteLiveAccess: { ...this.settings.remoteLiveAccess, ...frame.remoteLiveAccess } };
        if (frame.githubAccountChoicePatch !== undefined) {
          const choices = { ...this.settings.githubAccountChoices };
          for (const [host, login] of Object.entries(frame.githubAccountChoicePatch)) {
            if (login === null) delete choices[host]; else choices[host] = login;
          }
          this.settings = { ...this.settings, githubAccountChoices: choices };
        }
        if (frame.sourceControlCustomInstructions !== undefined) this.settings = { ...this.settings, sourceControlCustomInstructions: frame.sourceControlCustomInstructions.trim() };
        if (frame.followChangeRequestTemplates !== undefined) this.settings = { ...this.settings, followChangeRequestTemplates: frame.followChangeRequestTemplates };
        if (frame.finalConfirm !== undefined) this.settings = { ...this.settings, finalConfirm: frame.finalConfirm };
        if (frame.promptSuggestions !== undefined) this.settings = { ...this.settings, promptSuggestions: frame.promptSuggestions };
        if (frame.lanConnections !== undefined) {
          // An older UI's switch: the mode it stored goes (HostSettings.direct_mode doc, TS-1).
          const { directMode: _cleared, ...rest } = this.settings;
          this.settings = { ...rest, lanConnections: frame.lanConnections };
          if (this.lanScene !== null) queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        }
        if (frame.directMode !== undefined) {
          this.settings = { ...this.settings, directMode: frame.directMode, lanConnections: frame.directMode === "lan" };
          if (this.lanScene !== null) queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        }
        if (instructions !== undefined) this.settings = { ...this.settings, threadTitleInstructions: instructions };
        if (frame.disabledGlobalSkills !== undefined) this.settings = { ...this.settings, disabledGlobalSkills: [...frame.disabledGlobalSkills] };
        if (frame.agentToolListing !== undefined) this.settings = { ...this.settings, agentToolListing: frame.agentToolListing };
        if (frame.mcpLazyStartServers !== undefined) this.settings = { ...this.settings, mcpLazyStartServers: frame.mcpLazyStartServers };
        if (frame.mcpEagerServers !== undefined) this.settings = { ...this.settings, mcpEagerServers: frame.mcpEagerServers };
        if (frame.enableAgentThemeWrites !== undefined) this.settings = { ...this.settings, enableAgentThemeWrites: frame.enableAgentThemeWrites };
        if (frame.disabledBuiltInSkills !== undefined) this.settings = { ...this.settings, disabledBuiltInSkills: [...frame.disabledBuiltInSkills] };
        if (frame.storageCleanup !== undefined) this.settings = { ...this.settings, storageCleanup: { ...this.settings.storageCleanup, ...frame.storageCleanup } };
        // v1 WORKTREE_CLEANUP_OFF (Turn off): with every worktree rule off, the pending preview goes.
        if (frame.storageCleanup !== undefined) {
          const rules = this.settings.storageCleanup;
          if (rules.worktreeAfterDays === null && rules.worktreeSettledAfterDays === null && rules.worktreeKeepRecent === null && !rules.worktreeOnArchive && !rules.worktreeOnDelete && !rules.worktreeOnMerge && !rules.worktreeUnchanged) this.clearCleanupPreview();
        }
        if (frame.worktreeCleanup !== undefined) {
          if (frame.worktreeCleanup === null) {
            const { worktreeCleanup: _previous, ...remaining } = this.settings;
            this.settings = remaining;
          } else if (frame.worktreeCleanup.mode === "off") {
            this.settings = { ...this.settings, worktreeCleanup: { mode: "off" } };
          } else {
            const current = this.settings.worktreeCleanup;
            const global = this.settings.storageCleanup;
            const source = current?.mode === "custom" ? current.rules : {
              worktreeKeepWhen: global.worktreeKeepWhen, worktreeAfterDays: global.worktreeAfterDays,
              worktreeSettledAfterDays: global.worktreeSettledAfterDays, worktreeOnMerge: global.worktreeOnMerge,
              worktreeOnDelete: global.worktreeOnDelete, worktreeUnchanged: global.worktreeUnchanged,
              worktreeOnArchive: global.worktreeOnArchive, worktreeSnapshotChanges: global.worktreeSnapshotChanges,
              worktreeKeepRecent: global.worktreeKeepRecent,
            };
            this.settings = { ...this.settings, worktreeCleanup: { mode: "custom", rules: { ...source, ...frame.worktreeCleanup.rules } } };
          }
        }
        if (frame.snoozePresets !== undefined) this.settings = { ...this.settings, snoozePresets: [...frame.snoozePresets] };
        if (frame.snoozeLimitedThreads !== undefined) this.settings = { ...this.settings, snoozeLimitedThreads: frame.snoozeLimitedThreads };
        if (frame.autoResumeLimitedThreads !== undefined) this.settings = { ...this.settings, autoResumeLimitedThreads: frame.autoResumeLimitedThreads };
        if (frame.sidebarAutoSettleOnMerge !== undefined) this.settings = { ...this.settings, sidebarAutoSettleOnMerge: frame.sidebarAutoSettleOnMerge };
        if (frame.sidebarAutoSettleKeepPullRequests !== undefined) this.settings = { ...this.settings, sidebarAutoSettleKeepPullRequests: frame.sidebarAutoSettleKeepPullRequests };
        if (frame.keepAwakeWhileAgentsWork !== undefined) this.settings = { ...this.settings, keepAwakeWhileAgentsWork: frame.keepAwakeWhileAgentsWork };
        if (frame.providerOrder !== undefined) this.settings = { ...this.settings, providerOrder: [...frame.providerOrder] };
        if (frame.computerUseEnabled !== undefined) {
          this.settings = { ...this.settings, computerUseEnabled: frame.computerUseEnabled };
          if (this.computerUsePermissionsFixture !== null) {
            this.computerUsePermissionsFixture = {
              ...this.computerUsePermissionsFixture,
              enabled: frame.computerUseEnabled,
            };
          }
        }
        if (frame.showAgentCursor !== undefined) {
          this.settings = { ...this.settings, showAgentCursor: frame.showAgentCursor };
        }
        if (frame.cursorNameLabel !== undefined) {
          this.settings = { ...this.settings, cursorNameLabel: frame.cursorNameLabel };
        }
        if (frame.cursorWindowBorder !== undefined) {
          this.settings = { ...this.settings, cursorWindowBorder: frame.cursorWindowBorder };
        }
        if (frame.memoryEnabled !== undefined) {
          this.settings = { ...this.settings, memoryEnabled: frame.memoryEnabled };
        }
        if (frame.memorySyncEnabled !== undefined) {
          this.settings = { ...this.settings, memorySyncEnabled: frame.memorySyncEnabled };
        }
        if (frame.proactiveBot !== undefined) {
          this.settings = { ...this.settings, proactiveBot: frame.proactiveBot };
          this.emitProactiveChanged();
        }
        if (frame.memoryDreamModel !== undefined) this.settings = { ...this.settings, memoryDreamModel: frame.memoryDreamModel };
        if (frame.memoryDreamAuthorizedProviders !== undefined) {
          this.settings = { ...this.settings, memoryDreamAuthorizedProviders: frame.memoryDreamAuthorizedProviders };
        }
        this.memory?.applySettingsPatch({
          ...(frame.memoryEnabled !== undefined ? { memoryEnabled: frame.memoryEnabled } : {}),
          ...(frame.memorySyncEnabled !== undefined ? { memorySyncEnabled: frame.memorySyncEnabled } : {}),
          ...(frame.memoryDreamModel !== undefined ? { memoryDreamModel: frame.memoryDreamModel } : {}),
        });
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({});
      }
      case "upsert_mcp_server": {
        if (frame.name.toLowerCase() === "goat") {
          return this.fail("invalid_request", "The name 'goat' is reserved for GOAT's built-in MCP server.");
        }
        if (!/^[a-z0-9][a-z0-9-]{0,39}$/.test(frame.name)) {
          return this.fail("invalid_request", "Name must start with a lowercase letter or number and contain at most 40 lowercase letters, numbers, or hyphens.");
        }
        const existing = this.settings.mcpServers[frame.name];
        const stageSecrets = (
          kind: "env" | "header",
          entries: Record<string, { kind: "keep" } | { kind: "value"; value: string } | { kind: "reference"; reference: { provider: string; reference: string } }>,
          existingSlots: Record<string, McpSecretSlot> | undefined,
        ): Record<string, McpSecretSlot> | string => {
          const slots: Record<string, McpSecretSlot> = {};
          const keyRe = kind === "env" ? /^[A-Za-z_][A-Za-z0-9_]*$/ : /^[A-Za-z0-9-]{1,64}$/;
          for (const [k, v] of Object.entries(entries)) {
            if (!keyRe.test(k)) return `Invalid ${kind === "env" ? "environment variable" : "HTTP header"} name.`;
            const storeKey = `${frame.name}:${kind}:${k}`;
            if (v.kind === "keep" || (v.kind === "value" && v.value === "\u2022\u2022\u2022\u2022\u2022\u2022")) {
              const prev = existingSlots?.[k];
              if (!prev || !this.mcpSecrets.has(storeKey)) {
                return `Cannot keep secret for '${k}': no existing secret is stored.`;
              }
              slots[k] = prev;
            } else if (v.kind === "value") {
              this.mcpSecrets.set(storeKey, v.value);
              slots[k] = { hasValue: true, source: "stored" };
            } else {
              this.mcpSecrets.set(storeKey, JSON.stringify(v.reference));
              slots[k] = { hasValue: true, source: "reference", referenceProvider: v.reference.provider };
            }
          }
          return slots;
        };
        let nextConfig: McpServerConfig;
        if (frame.server.transport === "stdio") {
          if (!frame.server.command.trim()) return this.fail("invalid_request", "Command must not be empty.");
          const existingSlots = existing?.transport === "stdio" ? existing.env : undefined;
          const slots = stageSecrets("env", frame.server.env ?? {}, existingSlots);
          if (typeof slots === "string") return this.fail("invalid_request", slots);
          nextConfig = { transport: "stdio", enabled: frame.server.enabled ?? true, command: frame.server.command, args: frame.server.args ?? [], env: slots };
        } else {
          try {
            const raw = frame.server.url;
            const parsed = new URL(raw);
            const loopback = parsed.hostname === "localhost" || parsed.hostname === "[::1]" || /^127(?:\.\d{1,3}){3}$/.test(parsed.hostname);
            const hasUserAt = /^[a-z][a-z0-9+.-]*:\/\/[^/?#]*@/i.test(raw.trim().replace(/[\t\n\r]/g, "").replaceAll("\\", "/"));
            if (!((parsed.protocol === "https:" || (parsed.protocol === "http:" && loopback)) && !hasUserAt && !parsed.username && !parsed.password && !raw.includes("?") && !raw.includes("#"))) {
              throw new Error("bad url");
            }
          } catch {
            return this.fail("invalid_request", "URL must use HTTPS or loopback HTTP (localhost, 127.x.y.z, [::1]), without credentials, query, or fragment.");
          }
          const existingSlots = existing?.transport === "http" ? existing.headers : undefined;
          const slots = stageSecrets("header", frame.server.headers ?? {}, existingSlots);
          if (typeof slots === "string") return this.fail("invalid_request", slots);
          nextConfig = { transport: "http", enabled: frame.server.enabled ?? true, url: frame.server.url, headers: slots };
        }
        // Delete stale in-memory secrets for removed keys or switched transport.
        const activeKeys = new Set(
          Object.keys(nextConfig.transport === "stdio" ? nextConfig.env : nextConfig.headers).map(
            (k) => `${frame.name}:${nextConfig.transport === "stdio" ? "env" : "header"}:${k}`,
          ),
        );
        for (const key of [...this.mcpSecrets.keys()]) {
          if (key.startsWith(`${frame.name}:`) && !activeKeys.has(key)) this.mcpSecrets.delete(key);
        }
        this.settings = { ...this.settings, mcpServers: { ...this.settings.mcpServers, [frame.name]: nextConfig } };
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({ mcpServer: nextConfig });
      }
      case "remove_mcp_server": {
        if (frame.name.toLowerCase() === "goat") {
          return this.fail("invalid_request", "The name 'goat' is reserved for GOAT's built-in MCP server.");
        }
        if (!(frame.name in this.settings.mcpServers)) {
          return this.unavailable("mcp_server_not_found", "not_found", `No MCP server named '${frame.name}'.`);
        }
        const nextServers = { ...this.settings.mcpServers };
        delete nextServers[frame.name];
        for (const key of [...this.mcpSecrets.keys()]) {
          if (key.startsWith(`${frame.name}:`)) this.mcpSecrets.delete(key);
        }
        this.settings = { ...this.settings, mcpServers: nextServers };
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({});
      }
      case "patch_mcp_server": {
        // On/off and dropped keys of an existing server (the host's patch_mcp_server).
        const existing = this.settings.mcpServers[frame.name];
        if (!existing) return this.unavailable("mcp_server_not_found", "not_found", `No MCP server named '${frame.name}'.`);
        const removeKeys = frame.removeKeys ?? [];
        const keep = <T,>(slots: Record<string, T>) => Object.fromEntries(Object.entries(slots).filter(([key]) => !removeKeys.includes(key)));
        const enabled = frame.enabled ?? existing.enabled;
        const next = existing.transport === "stdio"
          ? { ...existing, enabled, env: keep(existing.env) }
          : { ...existing, enabled, headers: keep(existing.headers) };
        for (const key of removeKeys) {
          this.mcpSecrets.delete(`${frame.name}:${existing.transport === "stdio" ? "env" : "header"}:${key}`);
        }
        this.settings = { ...this.settings, mcpServers: { ...this.settings.mcpServers, [frame.name]: next } };
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({});
      }
      case "rescan_global_skills": {
        if (frame.machine) {
          const remote = this.world.remoteSkills?.[frame.machine.nodeId];
          if (!remote) return this.fail("invalid_request", "Unsupported remote panel request");
          return this.ok({ globalSkills: { globalSkillsDir: "", skills: remote } });
        }
        const disabled = new Set(this.settings.disabledGlobalSkills);
        const goat = this.globalSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) }));
        if (this.composerSkillRoots === null) {
          return this.ok({ globalSkills: { globalSkillsDir: this.globalSkillsDir, skills: goat } });
        }
        // Send-path precedence as goat2-host lists it: workspace (with threadId/cwd) > goat > user-global roots >
        // built-ins (with includeBuiltIn), deduped by slug.
        const roots = this.composerSkillRoots;
        const scoped = frame.threadId !== undefined || frame.cwd !== undefined;
        const ordered = [
          ...(scoped ? roots.filter((s) => s.source === "workspace") : []),
          ...goat,
          ...roots.filter((s) => s.source !== "workspace" && s.source !== "builtin"),
          ...(frame.includeBuiltIn === true ? roots.filter((s) => s.source === "builtin") : []),
        ];
        const seen = new Set<string>();
        const skills = ordered.filter((s) => {
          const slug = s.slug ?? s.name;
          if (seen.has(slug)) return false;
          seen.add(slug);
          return true;
        });
        return this.ok({ globalSkills: { globalSkillsDir: this.globalSkillsDir, skills } });
      }
      case "remove_global_skill": {
        const prefix = "goat:";
        const folder = frame.name.startsWith(prefix) ? frame.name.slice(prefix.length) : "";
        if (!/^[a-z0-9][a-z0-9-]{0,63}$/.test(folder)) {
          return this.fail("invalid_request", "Invalid global skill name");
        }
        const before = this.globalSkills.length;
        this.globalSkills = this.globalSkills.filter((s) => s.name !== frame.name);
        if (this.globalSkills.length === before) {
          return this.unavailable("skill_not_found", "not_found", "Skill not found");
        }
        if (this.settings.disabledGlobalSkills.includes(frame.name)) {
          this.settings = {
            ...this.settings,
            disabledGlobalSkills: this.settings.disabledGlobalSkills.filter((n) => n !== frame.name),
          };
          for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        }
        const disabled = new Set(this.settings.disabledGlobalSkills);
        const skills = this.globalSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) }));
        return this.ok({ globalSkills: { globalSkillsDir: this.globalSkillsDir, skills } });
      }
      case "answer_secret_request":
        // Refused in command() before the dedupe cache; never reached.
        return this.unavailable("not_available", "unavailable", "answer_secret_request is not available in the demo host.");
      case "get_machine_new_thread_options": {
        const options = this.world.machineOptions?.[frame.machine.nodeId];
        if (options) return this.ok({ machineNewThreadOptions: options });
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      }
      case "retry_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const latest = [...t.lines].reverse().find((entry) => entry.type === "run.started" || entry.type === "run.finished");
        if (!frame.expectedRunId || latest?.type !== "run.finished" || latest.outcome !== "failed" || latest.runId !== frame.expectedRunId) return this.unavailable("not_available", "unavailable", "retry_thread is not available in the demo host.");
        const start = [...t.lines].reverse().find((entry) => entry.type === "run.started" && entry.runId === frame.expectedRunId);
        const open = this.openRequestIds(t);
        for (const entry of t.lines.filter((entry) => entry.type === "request.opened" && entry.kind === "usage_limit" && open.has(entry.requestId))) {
          if (entry.type === "request.opened") this.append(t, { type: "request.resolved", requestId: entry.requestId, outcome: "withdrawn" });
        }
        this.startDemoRun(t, start?.type === "run.started" ? start.inputIds : []);
        return this.ok({ threadId: t.card.id });
      }
      case "approve_worktree_script":
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      case "change_thread_workspace": {
        if (frame.machine) return this.unavailable("remote_unsupported", "unavailable", "Changing a remote thread's workspace is not available.");
        const thread = this.world.threads[frame.threadId];
        if (!thread) return this.fail("thread_not_found", "No such thread.");
        if (thread.card.archivedAt || this.activeRun(thread)) return this.fail("not_allowed", "Stop the thread before changing its worktree.");
        const previous = thread.card.workspace;
        if ((frame.expectedWorktreePath !== undefined && frame.expectedWorktreePath !== (previous?.worktreePath ?? null)) ||
            (frame.expectedBranch !== undefined && frame.expectedBranch !== (previous?.branch ?? null))) return this.fail("invalid_request", "thread workspace changed; retry");
        if (frame.workspaceStrategy.type !== "existing_worktree" && frame.workspaceStrategy.type !== "root") return this.fail("invalid_request", "select an existing worktree");
        if (frame.workspaceStrategy.type === "existing_worktree") {
          const { worktreePath, branch } = frame.workspaceStrategy;
          const refs = this.world.refs?.[previous?.worktreePath ?? previous?.root ?? thread.card.engine.cwd]?.refs ?? [];
          if (!refs.some((ref) => ref.worktreePath === worktreePath && (!branch || ref.name === branch))) return this.fail("invalid_request", "target is not a registered worktree of this repository");
        }
        const workspace = demoWorkspace(previous?.root ?? thread.card.engine.cwd, frame.workspaceStrategy, thread.card.id);
        this.append(thread, { type: "thread.changed", workspace });
        this.touch(thread, { workspace, effectiveCwd: workspace.worktreePath ?? workspace.root });
        return this.ok({});
      }
      case "handoff_worktree": {
        const t = this.world.threads[frame.threadId];
        if (!this.world.worktreeHandoffScene || !t?.card.workspace) return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
        const worktreePath = `/demo/worktrees/${frame.branch.replace(/[^A-Za-z0-9._-]+/g, "-")}`;
        const workspace = { mode: "worktree" as const, root: t.card.workspace.root, worktreePath, branch: frame.branch, baseRef: "main", managed: true, preparation: "ready" as const };
        this.append(t, { type: "thread.changed", workspace });
        this.touch(t, { workspace, effectiveCwd: worktreePath });
        return this.ok({ worktreeHandoff: { worktreePath, branch: frame.branch, baseRef: "main", startedFromOrigin: false,
          setupScript: { status: "completed", scriptName: "pnpm install", exitCode: 1, outputTail: "ERR_PNPM_OUTDATED_LOCKFILE  Cannot install with frozen-lockfile" },
          continuation: { status: "skipped" }, note: null } });
      }
      // Like the real host's asset service (crates/goat2-host/src/assets), with data: URLs for the demo.
      case "create_asset_url": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const asset = t.assets?.[frame.attachmentId];
        if (!asset) return this.unavailable("attachment_not_found", "not_found", "This attachment is no longer available.");
        return this.ok({ assetUrl: { relativeUrl: demoAssetUrl(asset), expiresAt: Date.parse(this.opts.now()) + 3_600_000 } });
      }
      case "native_app_icon_url": {
        const listing = this.desktopAppsListing ?? DEFAULT_FAKE_DESKTOP_APPS;
        const appRef = frame.app;
        if (appRef._tag === "app-path") {
          const p = appRef.path;
          if (!p.startsWith("/") || p.includes("..") || !p.toLowerCase().endsWith(".app")) {
            return this.fail("invalid_request", "Invalid native app bundle path.");
          }
        }
        const matched = listing.apps.find((entry) => {
          if (appRef._tag === "app-path") return entry.path?.toLowerCase() === appRef.path.toLowerCase();
          if (appRef._tag === "bundle-id") return entry.bundleId?.toLowerCase() === appRef.bundleId.toLowerCase() || entry.id.toLowerCase() === appRef.bundleId.toLowerCase();
          if (appRef._tag === "app-id") return entry.bundleId?.toLowerCase() === appRef.appId.toLowerCase() || entry.id.toLowerCase() === appRef.appId.toLowerCase();
          return (
            entry.name.toLowerCase() === appRef.displayName.toLowerCase() ||
            (entry.aliases?.some((a) => a.toLowerCase() === appRef.displayName.toLowerCase()) ?? false)
          );
        });
        if (!matched) {
          return this.unavailable("not_found", "not_found", "Native app icon was not found.");
        }
        const relativeUrl =
          matched.iconUrl ??
          "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        return this.ok({ assetUrl: { relativeUrl, expiresAt: Date.parse(this.opts.now()) + 3_600_000 } });
      }
      case "surface_icon_url": {
        const hash = frame.iconHash;
        if (!/^[0-9a-f]{64}$/u.test(hash)) {
          return this.fail("invalid_request", "Invalid surface icon hash.");
        }
        const FAKE_SURFACE_ICONS: Readonly<Record<string, string>> = {
          d8fe6e1a7b6d7591dd05ee405d3e1d99156791578f03513f6bdfc938e63bbc43:
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAf0lEQVR42u3XwQ2AQAhE0S3Gi6ftv7q1Ag0MHxcNk3h13sEgjNFx5DjnsjzbinGIWoxAqHIJQZe7EFnlZoTlJXcJA9RiL6QmgCqXEaUBahrwn2+gBICcAw1In4bf/BeQ8yBtH3gF8ISIAsJ7YQSAbMYqALsPvAD8QrIC+oj15ALr2A6fqqklnwAAAABJRU5ErkJggg==",
          "11a21a21cb89d372c3abb50c344cb04360c23498d12b792990d5b82f96f7a72b":
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAcUlEQVR42mNgwAI+HTL4TwvMQAjQymKiHEIvy7E6gt6WYzhiQB0wUJbDHTHqgFEHXFsq838gMcOfP7/+DyQedcCoAzAccOfeI5ri0SgYdcBoIhx1wGgixHAACAyY72FgwB0wEI7A2j8cUMvp4RBsdgEATaaL1GpKC8AAAAAASUVORK5CYII=",
        };
        const relativeUrl = FAKE_SURFACE_ICONS[hash];
        if (!relativeUrl) {
          return this.unavailable("attachment_not_found", "not_found", "Surface icon was not found.");
        }
        return this.ok({ assetUrl: { relativeUrl, expiresAt: Date.parse(this.opts.now()) + 3_600_000 } });
      }
      // P3-R serves this in the real host (McpApp rows); the demo host does not.
      case "mcp_app_request":
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      case "handoff_take_over":
      {
        // Checked like the real host (thread, open request, kind), then not available until a screen
        // owner (P3-B tab, P3-U desktop) takes it.
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (!this.openRequestIds(t).has(frame.requestId)) return this.fail("request_not_found", "That request is no longer open.");
        const opened = t.lines.find((l) => l.type === "request.opened" && l.requestId === frame.requestId);
        if (opened?.type === "request.opened" && opened.kind !== "handoff") return this.fail("invalid_request", "Only a handoff request can be taken over.");
        return this.unavailable("not_available", "unavailable", "Taking over an agent's screen is not available in the demo host.");
      }
      case "mark_read":
        // Tests only: refuse a read with a real error (a read that failed, not a host without read state).
        if (this.refuseMarkRead !== null) return { type: "command_result", ok: false, error: { code: this.refuseMarkRead, reason: "internal", message: "The read was refused.", retryable: true } } as unknown as CommandResult;
        return this.unavailable("fake_host_unsupported", "unavailable", "The demo host does not serve mark_read.");
      case "list_bot_notes":
      case "write_bot_notes":
      case "work_stall_wait":
      case "work_stall_stop":
      case "list_bot_work":
        // Not simulated: the demo host says so instead of pretending the command worked.
        return this.unavailable("fake_host_unsupported", "unavailable", `The demo host does not serve ${frame.type}.`);
      case "stop_computer_use": {
        const nowMs = Date.parse(this.opts.now());
        const stoppedAt = Number.isFinite(nowMs) ? nowMs : Date.now();
        const reason =
          typeof frame.reason === "string" && frame.reason.trim().length > 0
            ? frame.reason
            : "Stopped computer use";
        this.emitComputerUseState({ emergencyStopped: true, reason, stoppedAt });
        return this.ok({
          computerUseState: { emergencyStopped: true, reason, stoppedAt },
        });
      }
      case "resume_computer_use": {
        this.emitComputerUseState({ emergencyStopped: false });
        return this.ok({
          computerUseState: { emergencyStopped: false },
        });
      }
      case "memory_list_files":
      case "memory_read_file":
      case "memory_write_file":
      case "memory_search":
      case "memory_forget":
      case "memory_sync_now":
      case "memory_compact":
      case "memory_rebuild_index":
      case "memory_dream_now":
      case "memory_cancel_dream":
      case "memory_dream_pending":
      case "memory_dream_resolve":
      case "memory_turn_receipt":
      case "memory_approve_pending_l1":
      case "memory_reject_pending_l1":
      case "memory_list_history_runs":
      case "memory_revert_run":
      case "memory_semantic_action":
      case "memory_effective_prompt":
      case "memory_remove_file":
      case "memory_external_sources":
      case "memory_external_source_add":
      case "memory_external_source_refresh":
      case "memory_external_source_remove":
        if (this.memory) return this.memory.handleCommand(frame);
        return this.unavailable("not_available", "unavailable", "Memory is not available on this host yet.");
      case "list_scheduled_tasks":
      case "create_scheduled_task":
      case "update_scheduled_task":
      case "delete_scheduled_task":
      case "run_scheduled_task":
        return this.unavailable("not_available", "unavailable", "Scheduled tasks are not available on the demo host.");
      case "list_secrets":
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        return this.ok({ secrets: this.managedSecrets.map((e) => ({ ...e })) });
      case "create_secret": {
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        const name = frame.name.trim();
        if (!name || !frame.value) {
          return this.fail("invalid_request", "Secret name and value are required.");
        }
        if (this.managedSecrets.some((e) => e.name === name && e.scope === frame.scope)) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "conflict",
              reason: "already_exists",
              message: `Secret "${name}" already exists in scope "${frame.scope}".`,
              retryable: false,
            },
          };
        }
        const entry: ManagedSecretEntry = {
          id: `sec_fake_${++this.managedSecretSeq}`,
          name,
          scope: frame.scope,
          ...(frame.domain ? { domain: frame.domain } : {}),
          ...(frame.description ? { description: frame.description } : {}),
          source: "local_vault",
          createdAt: this.opts.now(),
        };
        this.managedSecrets.push(entry);
        return this.ok({ secret: { ...entry } });
      }
      case "rotate_secret": {
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        const idx = this.managedSecrets.findIndex((e) => e.id === frame.id);
        const current = this.managedSecrets[idx];
        if (current === undefined) return this.unavailable("not_found", "not_found", `Secret "${frame.id}" not found.`);
        const updated: ManagedSecretEntry = { ...current, rotatedAt: this.opts.now() };
        this.managedSecrets[idx] = updated;
        return this.ok({ secret: { ...updated } });
      }
      case "revoke_secret": {
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        const idx = this.managedSecrets.findIndex((e) => e.id === frame.id);
        if (idx === -1) return this.unavailable("not_found", "not_found", `Secret "${frame.id}" not found.`);
        this.managedSecrets.splice(idx, 1);
        return this.ok({ revokedSecretId: frame.id });
      }
      case "slack_channel":
        // The demo host never advertises host_status.slackChannel, so the web never sends this.
        return this.unavailable("not_available", "unavailable", "Slack is not available on the demo host.");
      case "bot_channel":
        if (!this.botChannelsServed) {
          return this.unavailable("not_available", "unavailable", "Bot channels are not available on the demo host.");
        }
        return this.ok({ botChannel: runFakeBotChannelOp(this, frame.request, now) });
      case "proactive_action": {
        const outcome = this.proactiveStore.handleAction(frame.action, this.proactiveSettings(), this.proactiveNowMs(), this.proactiveMainBotId(), this.proactiveDemoThreadId());
        if (!outcome.ok) return this.fail(outcome.code, outcome.message);
        if (outcome.nextSettings !== undefined) this.settings = { ...this.settings, proactiveBot: outcome.nextSettings };
        if (outcome.emitSettings) { for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false }); }
        if (outcome.emitStatus) this.emitProactiveChanged();
        return this.ok({ proactive: outcome.result });
      }
      case "import_from_dev": {
        if (this.devImportStatus === null || !this.devImportStatus.available) {
          return this.unavailable("not_available", "unavailable", "Import from GOAT 2 (Dev) is not available on this host.");
        }
        this.devImportStatus = { ...this.devImportStatus, offerPrompt: false };
        for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
        const report: DevImportReport = this.devImportReport ?? {
          settings: "imported",
          providerInstances: "imported",
          providerInstancesImported: 2,
          projects: "imported",
          projectsImported: 1,
          projectsSkipped: 0,
          approvedSetupScripts: "not_found",
          approvedSetupScriptsImported: 0,
        };
        return this.ok({ devImport: { ...report } });
      }
      // The demo host has no GOAT 1 data folder to import from (#5518).
      case "import_goat1_threads":
        return this.unavailable("not_available", "unavailable", "There is no GOAT 1 data folder in this demo.");
      case "dismiss_dev_import_offer": {
        if (this.devImportStatus === null) {
          return this.unavailable("not_available", "unavailable", "Import from GOAT 2 (Dev) is not available on this host.");
        }
        this.devImportStatus = { ...this.devImportStatus, offerPrompt: false };
        for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
        return this.ok({ accepted: true });
      }
    }
  }
}

// The web's frame-src (apps/web/index.html CSP) allows blob: but not data:, so a page a frame shows (an html.render page)
// gets one blob: URL per asset, as the real host's same-origin asset URL would load; other files stay data: URLs.
const demoPageUrls = new WeakMap<object, string>();
function demoAssetUrl(asset: { readonly mime: string; readonly body: string }): string {
  if (asset.body.startsWith(`data:${asset.mime};base64,`)) return asset.body;
  if (asset.mime === "text/html" && typeof URL.createObjectURL === "function") {
    let url = demoPageUrls.get(asset);
    if (url === undefined) {
      url = URL.createObjectURL(new Blob([asset.body], { type: "text/html" }));
      demoPageUrls.set(asset, url);
    }
    return url;
  }
  return `data:${asset.mime};charset=utf-8,${encodeURIComponent(asset.body)}`;
}

interface FakeBotChannelStore {
  seq: number;
  connections: ChannelConnectionConfig[];
  linkedUsers: Map<string, ChannelLinkedUserView[]>;
  pendingOAuth: Map<string, { platform: ChannelPlatform; connectionId?: string }>;
}
const fakeBotChannelStores = new WeakMap<object, FakeBotChannelStore>();
const makeFakeConn = (p: ChannelPlatform, id: string, name: string, scopeId: string, handle: string, mode: "oauthManaged" | "byob" = "oauthManaged"): ChannelConnectionConfig => ({
  connectionId: id, platform: p, mode, enabled: true, status: "connected", displayName: name, externalScopeId: scopeId, botHandle: handle,
  hasAppToken: mode === "byob" && p === "slack", hasBotToken: true, hasUserToken: false, hasSigningSecret: false, hasPublicKey: false,
  authMode: "linked", unlinkedRuntimeModeCeiling: "full-access", channelScope: "all", allowedScopeIds: [], botBindings: [],
  attachmentCapability: { inboundDirect: p !== "telegram" || mode === "byob", outboundDirect: p === "slack" || mode === "byob" },
});
function fakeBotChannelStore(host: object): FakeBotChannelStore {
  let store = fakeBotChannelStores.get(host);
  if (!store) {
    const slack = { ...makeFakeConn("slack", "slack-ws-acme", "Acme Engineering", "T01ACMEENG", "@goat-acme"), botBindings: [{ scopeId: "C01DEPLOY", botId: "main", label: "#deployments" }] };
    const discord = makeFakeConn("discord", "discord-srv-labs", "GOAT Labs Server", "118293847561029384", "GOAT#0001");
    store = {
      seq: 4, connections: [slack, discord], pendingOAuth: new Map(),
      linkedUsers: new Map([
        ["slack-ws-acme", [{ externalUserId: "U01JUN", externalScopeId: "T01ACMEENG", goatAccountId: "acct_demo", linkedAt: "2026-12-10T09:00:00Z", displayName: "Jun" }]],
        ["discord-srv-labs", [{ externalUserId: "998877665544332211", externalScopeId: "118293847561029384", goatAccountId: "acct_demo", linkedAt: "2026-12-10T09:15:00Z", displayName: "jun.dev" }]],
      ]),
    };
    fakeBotChannelStores.set(host, store);
  }
  return store;
}
function fakeChannelScopes(platform: ChannelPlatform): ChannelScopeOption[] {
  if (platform === "slack") return [{ id: "C01DEPLOY", name: "deployments", isPrivate: false, isMember: true, kind: "channel" }, { id: "C02ENGCORE", name: "eng-core", isPrivate: false, isMember: true, kind: "channel" }];
  if (platform === "discord") return [{ id: "120000000000000001", name: "bot-ops", isPrivate: false, isMember: true, kind: "text" }, { id: "120000000000000002", name: "incidents", isPrivate: true, isMember: true, kind: "text" }];
  return [{ id: "-1001928374650", name: "GOAT Ops Group", isPrivate: true, isMember: true, kind: "supergroup" }];
}
function runFakeBotChannelOp(host: object, request: BotChannelOp, now: string): BotChannelResult {
  const store = fakeBotChannelStore(host);
  const find = (id: string) => store.connections.find((c) => c.connectionId === id);
  const upsert = (conn: ChannelConnectionConfig) => {
    const idx = store.connections.findIndex((c) => c.connectionId === conn.connectionId);
    if (idx >= 0) store.connections[idx] = conn; else store.connections.push(conn);
  };
  switch (request.op) {
    case "list_connections":
      return { kind: "connections", connections: request.platform ? store.connections.filter((c) => c.platform === request.platform) : [...store.connections] };
    case "get_connection": {
      const conn = find(request.connectionId) ?? store.connections[0];
      if (!conn) throw new Error("Channel connection not found.");
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "start_oauth": {
      const state = `st_${request.platform}_${++store.seq}`;
      store.pendingOAuth.set(state, { platform: request.platform, ...(request.connectionId ? { connectionId: request.connectionId } : {}) });
      const authorizeUrl = request.platform === "telegram" ? `https://t.me/trygoat_ai_bot?start=${state}` : `https://auth.trygoat.ai/channels/${request.platform}/authorize?state=${state}`;
      return { kind: "oauth_start", oauthStart: { authorizeUrl, state, expiresAtMs: Date.now() + 600_000, ...(request.platform === "telegram" ? { deepLinkBotHandle: "@trygoat_ai_bot" } : {}), manualHandoffSupported: true } };
    }
    case "complete_oauth": {
      const pending = store.pendingOAuth.get(request.state);
      store.pendingOAuth.delete(request.state);
      const id = pending?.connectionId ?? `${request.platform}-oauth-${++store.seq}`;
      const existing = find(id);
      const name = request.platform === "slack" ? `Workspace #${store.seq}` : request.platform === "discord" ? `Discord Server #${store.seq}` : "@trygoat_ai_bot · Direct Chat";
      const scopeId = request.platform === "slack" ? `T0${store.seq}DEMO` : request.platform === "discord" ? `1182938475610${store.seq}` : `700100${store.seq}`;
      const handle = request.platform === "telegram" ? "@trygoat_ai_bot" : request.platform === "discord" ? "GOAT#0001" : "@goat";
      const conn: ChannelConnectionConfig = existing ? { ...existing, status: "connected", enabled: true } : makeFakeConn(request.platform, id, name, scopeId, handle);
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "configure_byob": {
      const id = request.connectionId ?? `${request.platform}-byob-${++store.seq}`;
      const prev = find(id);
      const clear = request.credentials?.clearCredentials === true;
      const base = prev ?? makeFakeConn(request.platform, id, request.platform === "telegram" ? "@my_goat_bot" : request.platform === "discord" ? "Custom Discord Bot" : "Custom Slack App", `${request.platform}_byob_${store.seq}`, request.platform === "telegram" ? "@my_goat_bot" : "@goat", "byob");
      const conn: ChannelConnectionConfig = {
        ...base, mode: "byob", enabled: clear ? false : request.enabled, status: clear || !request.enabled ? "disabled" : "connected",
        hasAppToken: clear ? false : Boolean(request.credentials?.appToken || prev?.hasAppToken),
        hasBotToken: clear ? false : Boolean(request.credentials?.botToken || prev?.hasBotToken),
        hasUserToken: clear ? false : Boolean(request.credentials?.userToken || prev?.hasUserToken),
        hasSigningSecret: clear ? false : Boolean(request.credentials?.signingSecret || prev?.hasSigningSecret),
        hasPublicKey: clear ? false : Boolean(request.credentials?.publicKey || prev?.hasPublicKey),
        authMode: request.authMode ?? base.authMode, unlinkedRuntimeModeCeiling: request.unlinkedRuntimeModeCeiling ?? base.unlinkedRuntimeModeCeiling,
        channelScope: request.channelScope ?? base.channelScope, allowedScopeIds: request.allowedScopeIds ? [...request.allowedScopeIds] : base.allowedScopeIds,
        botBindings: request.botBindings ? request.botBindings.map((b) => ({ ...b })) : base.botBindings,
      };
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "update_routing": {
      const prev = find(request.connectionId);
      if (!prev) throw new Error("Channel connection not found.");
      const conn: ChannelConnectionConfig = {
        ...prev, ...(request.enabled !== undefined ? { enabled: request.enabled, status: request.enabled ? "connected" : "disabled" } : {}),
        ...(request.authMode ? { authMode: request.authMode } : {}), ...(request.unlinkedRuntimeModeCeiling ? { unlinkedRuntimeModeCeiling: request.unlinkedRuntimeModeCeiling } : {}),
        ...(request.channelScope ? { channelScope: request.channelScope } : {}), ...(request.allowedScopeIds ? { allowedScopeIds: [...request.allowedScopeIds] } : {}),
        ...(request.botBindings ? { botBindings: request.botBindings.map((b) => ({ ...b })) } : {}),
      };
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "test_ping": {
      const conn = find(request.connectionId);
      return { kind: "ping", ping: { ok: true, ready: true, status: conn?.status ?? "connected", message: "Connected", latencyMs: 18, ...(conn?.displayName ? { displayName: conn.displayName } : {}), ...(conn?.botHandle ? { botHandle: conn.botHandle } : {}) }, ...(conn ? { connection: conn } : {}) };
    }
    case "reconnect":
    case "disconnect": {
      const prev = find(request.connectionId);
      if (!prev) throw new Error("Channel connection not found.");
      const conn: ChannelConnectionConfig = { ...prev, enabled: request.op === "reconnect", status: request.op === "reconnect" ? "connected" : "disabled" };
      upsert(conn);
      return { kind: "connection", connection: conn, linkedUsers: [...(store.linkedUsers.get(conn.connectionId) ?? [])] };
    }
    case "remove_connection":
      store.connections = store.connections.filter((c) => c.connectionId !== request.connectionId);
      store.linkedUsers.delete(request.connectionId);
      return { kind: "removed", connectionId: request.connectionId };
    case "issue_link_code": {
      const code = `G${String(++store.seq).padStart(3, "0")}-LINK`;
      const deepLinkUrl = request.platform === "telegram" ? `https://t.me/trygoat_ai_bot?start=${code}` : undefined;
      return { kind: "link_code", linkCode: { code, expiresAt: now, ...(deepLinkUrl ? { deepLinkUrl } : {}) } };
    }
    case "unlink_user": {
      const prev = find(request.connectionId);
      if (!prev) throw new Error("Channel connection not found.");
      const next = (store.linkedUsers.get(request.connectionId) ?? []).filter((u) => u.externalUserId !== request.externalUserId);
      store.linkedUsers.set(request.connectionId, next);
      return { kind: "connection", connection: prev, linkedUsers: next };
    }
    case "list_scopes":
      return { kind: "scopes", scopes: fakeChannelScopes(request.platform) };
  }
}
