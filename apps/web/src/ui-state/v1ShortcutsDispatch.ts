import { beginNewThreadDraft } from "../newThreadDraft.ts";
import { effectiveThreadCwd, isWorktreeCardNotReady } from "../host/threadCwd.ts";
// Daily GOAT 1 keyboard shortcut dispatch for GOAT 2 (W8-4).
// Keeps all shortcut execution logic and the ModelChip toggle bus out of App.tsx so App.tsx stays minimal.
// References GOAT 1 @916b5ccc1b2: apps/web/src/components/ChatView.tsx, Sidebar.tsx,
// components/chat/composerShortcuts.ts, components/chat/useThreadLifecycle.tsx, components/chat/OpenInPicker.tsx.
import { resetAppearanceToDefault } from "../appearance/appearanceRecovery.ts";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { RAIL_JUMP_KEYBINDING_COMMANDS } from "@goat2/contracts";
import {
  closeThreadRightPanelTab,
  moveWorkspaceFocus,
  toggleThreadRightPanelMaximized,
  confirmDialog,
  copyThreadReferenceMarkdown,
  getThreadConfirmations,
  hasClosedRightPanelViews,
  hasFavoriteEditorBridge,
  isConfirmDialogActive,
  isDefaultKeybindingCommand,
  openPathInFavoriteEditor,
  reopenClosedRightPanelView,
  resolveKeybindingCommand,
  unmodifiedKeybindingCommands,
  requestThreadRename,
  shortcutActionToast,
  toggleThreadDiffPanel,
  toggleThreadBrowser,
  toggleThreadRightPanel,
} from "../surfaces.shell.ts";
import type { HostClient } from "../host/client.ts";
import type { BotRowData } from "../host/store.ts";
import { botThreadKey } from "../host/cardSelectors.ts";
import { SETTINGS_GENERAL_PATH } from "../settings/SettingsMode.tsx";
import { runWithThreadConfirmation, type ConfirmDialogFn, type ThreadConfirmationSettings } from "../threads/threadConfirmations.ts";
import { remoteActionDetail } from "../host/remoteAction.ts";
import { canGoBackInUiHistory, canGoForwardInUiHistory } from "./history.ts";
import { persistenceActions } from "./persistenceTarget.ts";
import { composerStopActions } from "./escapeStack.ts";
import {
  deriveSidebarThreadIds,
  hasMountedSidebarThreadList,
  mayMatchDailyShortcutEvent,
  readDomShortcutContext,
  resolveAdjacentThreadId,
  resolveDailyShortcut,
  topOfPinnedRunOrderKey,
  visibleSidebarThreadIds,
  type DailyShortcutLookup,
  type ShortcutKeyEventLike,
} from "./shortcuts.ts";
import { cloudCode } from "../cloud-agents/cloudSidebarCode.ts";
import { cloudRefOfRow, openRowKey, placeOfRow } from "./rowPlace.ts";
import { isNewChatOpen, panelKeyOf, type UiState } from "./uiState.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { homeBotOrder } from "../bot-home/botHomeModel.ts";
import { stepBotId } from "./botNavigation.ts";
import { runBotTabCommand } from "./botTabCommands.ts";
import { innerSidebarJumpItems, railSlotElement, topSectionsToggle, visibleSpaceRows } from "./sidebarJump.ts";
import { webT } from "../i18n/index.ts";

export interface ModelPickerToggleRequest {
  readonly inSideChat: boolean;
}

type ModelPickerToggleListener = (detail: ModelPickerToggleRequest) => boolean | void;
const modelPickerListeners = new Set<ModelPickerToggleListener>();

/** Registers an active ThreadColumn or BotChat to open its ModelChip via openRequestNonce on modelPicker.toggle. */
export function subscribeModelPickerToggle(listener: ModelPickerToggleListener): () => void {
  modelPickerListeners.add(listener);
  return () => {
    modelPickerListeners.delete(listener);
  };
}

/**
 * Toggles the active ModelChip: if a ModelPicker panel is already open, clicks its expanded trigger button to close it;
 * otherwise notifies active ThreadColumn / BotChat subscribers so they increment ModelChip's openRequestNonce.
 * Returns true if a live model picker target handled the toggle.
 */
export function requestToggleModelPicker(options?: {
  readonly inSideChat?: boolean;
  readonly doc?: Document | null;
}): boolean {
  const doc = options?.doc ?? (typeof document !== "undefined" ? document : null);
  if (doc?.querySelector?.("[data-model-panel]")) {
    const trigger = doc.querySelector<HTMLElement>('[data-model-chip] button[aria-expanded="true"]');
    if (trigger) {
      trigger.click();
      return true;
    }
  }
  if (modelPickerListeners.size === 0) return false;
  const detail: ModelPickerToggleRequest = { inSideChat: options?.inSideChat ?? false };
  let handled = false;
  for (const listener of modelPickerListeners) {
    if (listener(detail) !== false) handled = true;
  }
  return handled;
}

/** Live resolved keybinding lookup backed by keybindingsStore (W6-W4 / W8-4). */
export const liveDailyShortcutLookup: DailyShortcutLookup = {
  resolveCommand: resolveKeybindingCommand,
  isDefaultCommandBinding: isDefaultKeybindingCommand,
  unmodifiedKeyCommands: unmodifiedKeybindingCommands,
};

export interface DailyShortcutStateSnapshot {
  readonly ui: UiState;
  readonly rows: ReadonlyArray<BotRowData>;
  readonly main: BotRowData | null;
  readonly bot: BotRowData | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly projects: ReadonlyArray<Project>;
  readonly rightPanelOpen?: boolean | undefined;
  readonly rightPanelOverlayOpen?: boolean | undefined;
}

export interface DailyShortcutDispatchDeps {
  readonly state: DailyShortcutStateSnapshot;
  readonly client: Pick<HostClient, "command"> & Partial<Pick<HostClient, "remoteThreadCommands">>;
  readonly setUi: (patch: Partial<UiState> | ((prev: UiState) => Partial<UiState>)) => void;
  readonly toggleSidebar: () => void;
  readonly toggleSidebarActivity?: (() => void) | undefined;
  readonly toggleBotRightPanel?: (() => void) | undefined;
  readonly closeRightPanelOverlay?: (() => void) | undefined;
  /** Opens the bot home's split thread picker; false when no bot is on screen. */
  readonly openSplitThread?: (() => boolean) | undefined;
  readonly toggleShortcutsHelp?: (() => void) | undefined;
  readonly closeShortcutsHelp?: (() => void) | undefined;
  readonly lookup?: DailyShortcutLookup | undefined;
  readonly doc?: Document | null | undefined;
  readonly platform?: string | undefined;
  readonly confirmDialogActive?: boolean | undefined;
  readonly toggleModelPicker?: ((detail: ModelPickerToggleRequest) => boolean) | undefined;
  readonly toggleRightPanel?: ((threadId: string | null) => void) | undefined;
  readonly toggleDiffPanel?: ((threadId: string | null) => void) | undefined;
  readonly toggleBrowser?: ((threadId: string | null) => boolean) | undefined;
  readonly reopenClosedView?: typeof reopenClosedRightPanelView | undefined;
  readonly hasClosedViews?: (() => boolean) | undefined;
  readonly closeRightPanelTab?: ((threadId: string | null) => boolean) | undefined;
  readonly copyThreadReference?: ((card: ThreadCard) => Promise<void> | void) | undefined;
  readonly hasFavoriteEditor?: (() => boolean) | undefined;
  readonly openFavoriteEditor?: ((cwd: string, projectRoot?: string) => Promise<boolean> | boolean) | undefined;
  readonly notifyError?: ((title: string, description?: string) => void) | undefined;
  readonly getThreadConfirmations?: (() => ThreadConfirmationSettings) | undefined;
  readonly confirmDialog?: ConfirmDialogFn | undefined;
}

export interface DispatchableKeyboardEvent extends ShortcutKeyEventLike {
  preventDefault(): void;
}

function resolveVisibleThreadIds(
  doc: Document | null,
  cur: DailyShortcutStateSnapshot,
): string[] {
  if (hasMountedSidebarThreadList(doc)) {
    return visibleSidebarThreadIds(doc).filter((id) => Object.hasOwn(cur.cards, id) || cloudRefOfRow(id) !== null);
  }
  return deriveSidebarThreadIds({
    cards: cur.cards,
    projects: cur.projects,
    activeThreadId: cur.ui.threadId,
    foldOpen: cur.ui.threadsFoldOpen ?? false,
    snoozedOpen: cur.ui.snoozedShelfOpen ?? false,
    readMarks: {
      positions: cur.ui.readPositions ?? {},
      firstSeen: cur.ui.firstSeenAnswers ?? {},
      hostReadState: cur.ui.hostReadState ?? false,
    },
  });
}

function pinnedOrderKeysFromCards(cards: Readonly<Record<string, ThreadCard>>): ReadonlyArray<string | null | undefined> {
  const keys: Array<string | null | undefined> = [];
  for (const card of Object.values(cards)) {
    if (card.kind === "bot" || card.archivedAt !== null || card.sideChatOf) continue;
    if (card.pinnedAt != null) keys.push(card.pinOrderKey);
  }
  return keys;
}

/** Cmd/Ctrl+W in the bot view (rightPanel.close): the right panel's peeked thread, then the sheet, then the panel. */
function closeBotRightPanel(cur: DailyShortcutStateSnapshot, deps: DailyShortcutDispatchDeps, event: DispatchableKeyboardEvent): boolean {
  const botPanelOpen = cur.rightPanelOpen ?? cur.ui.panelOpen;
  if (cur.ui.mode !== "bots" || !botPanelOpen) return false;
  event.preventDefault();
  if (cur.ui.panelThreadId) deps.setUi({ panelThreadId: null });
  else if (cur.rightPanelOverlayOpen && deps.closeRightPanelOverlay) deps.closeRightPanelOverlay();
  else deps.setUi({ panelOpen: false });
  return true;
}

/** The first visible match, preferring one inside the `scope` that holds the focused element (GOAT 1 openControl). */
function findVisibleButton(doc: Document | null | undefined, selector: string, scope: string): HTMLButtonElement | null {
  if (!doc) return null;
  const visible = (el: HTMLButtonElement) =>
    el.closest("[inert]") === null &&
    (typeof el.checkVisibility !== "function" || el.checkVisibility({ visibilityProperty: true }));
  const focusedScope = doc.activeElement?.closest?.(scope) ?? null;
  const inFocused = focusedScope ? Array.from(focusedScope.querySelectorAll<HTMLButtonElement>(selector)).find(visible) : undefined;
  return inFocused ?? Array.from(doc.querySelectorAll<HTMLButtonElement>(selector)).find(visible) ?? null;
}

export function resolveFavoriteEditorTarget(
  card: ThreadCard | null,
  projects: ReadonlyArray<Project>,
): { readonly cwd: string; readonly projectRoot?: string } | null {
  // A remote thread's folder is on another machine: never open the same path on this Mac (verdict 44a).
  if (!card || card.machine) return null;
  if (isWorktreeCardNotReady(card)) return null;
  const project = card.projectId ? projects.find((entry) => entry.id === card.projectId && !entry.deletedAt) : null;
  const projectRoot = project?.workspaceRoot || undefined;
  const cwd = effectiveThreadCwd(card) || (card.workspace?.mode === "worktree" ? "" : projectRoot) || "";
  if (!cwd) return null;
  return projectRoot ? { cwd, projectRoot } : { cwd };
}

/**
 * Resolves and executes a daily GOAT 2 keyboard shortcut event against live state and custom keybindings.
 * Returns true if the shortcut was dispatched and claimed.
 */
export function dispatchDailyShortcut(
  event: DispatchableKeyboardEvent,
  deps: DailyShortcutDispatchDeps,
): boolean {
  const lookup = deps.lookup ?? liveDailyShortcutLookup;
  // Plain typing never reaches the DOM context reads below (Perf-R4).
  if (!mayMatchDailyShortcutEvent(event, lookup, deps.platform)) return false;
  const cur = deps.state;
  // The bot view's chat is the shown bot's session thread or chat tab (#6310). Cards are keyed by machine-scoped key,
  // so a bot on the Hub (another machine) is looked up by that key, never by its bare thread id.
  const activeThreadId =
    cur.ui.mode === "threads"
      ? cur.ui.threadId
      : cur.ui.mode === "bots"
        ? (cur.bot ? botThreadKey(cur.bot) : null)
        : null;
  const activeCard = activeThreadId ? (cur.cards[activeThreadId] ?? null) : null;
  const doc = deps.doc ?? (typeof document !== "undefined" ? document : null);
  const focus = typeof Element !== "undefined" && event.target instanceof Element ? event.target : doc?.activeElement;
  const composer = focus?.closest?.('[data-chat-composer-form="true"]');
  const stop = composer ? composerStopActions.get(composer) : undefined;
  const canStopTurn = composer ? stop !== undefined : activeCard?.status === "running" && activeCard.fenced == null;
  const ctx = readDomShortcutContext(event, {
    confirmDialogActive: deps.confirmDialogActive ?? isConfirmDialogActive(),
    canStopTurn,
    ...(deps.platform !== undefined ? { platform: deps.platform } : {}),
    doc,
  });
  const action = resolveDailyShortcut(event, ctx, lookup);
  if (!action) return false;

  const notifyError =
    deps.notifyError ??
    ((title: string, description?: string) => {
      shortcutActionToast("error", title, description);
    });

  const cloud = cur.ui.mode === "threads" && cur.ui.cloudSessionRef ? cloudCode() : null;
  if (cloud && cur.ui.cloudSessionRef && cloud.runCloudShortcut(cloud.readCloudSessions(deps.client), action.type, cur.ui.cloudSessionRef, pinnedOrderKeysFromCards(cur.cards))) {
    event.preventDefault();
    return true;
  }

  switch (action.type) {
    case "open_command_palette":
      // Lifted GOAT 1 CommandPalette owns Cmd+K/Ctrl+K directly; V1CommandPalette's capture-phase guard blocks it over ConfirmDialog.
      return false;

    case "toggle_sidebar":
      event.preventDefault();
      deps.toggleSidebar();
      return true;

    case "toggle_sidebar_activity":
      if (cur.ui.mode !== "threads" || !deps.toggleSidebarActivity) return false;
      event.preventDefault();
      deps.toggleSidebarActivity();
      return true;

    case "toggle_sidebar_sections": {
      // The deferred section list owns the sections store, so the first frame only presses its button.
      const toggle = topSectionsToggle(doc);
      if (!toggle) return false;
      event.preventDefault();
      toggle.click();
      return true;
    }

    case "new_thread":
      event.preventDefault();
      beginNewThreadDraft({ intent: "default" });
      deps.setUi({ mode: "threads", threadId: null });
      return true;

    case "toggle_right_panel":
      event.preventDefault();
      if (cur.ui.mode === "threads") (deps.toggleRightPanel ?? toggleThreadRightPanel)(panelKeyOf(cur.ui));
      else if (deps.toggleBotRightPanel) deps.toggleBotRightPanel();
      else deps.setUi((s) => ({ panelOpen: !s.panelOpen }));
      return true;

    case "maximize_right_panel":
      if (cur.ui.mode !== "threads" || !toggleThreadRightPanelMaximized(panelKeyOf(cur.ui))) return false;
      event.preventDefault();
      return true;

    case "workspace_focus":
      if (!moveWorkspaceFocus(action.direction, event === FORWARDED_EVENT ? "panel" : undefined)) return false;
      event.preventDefault();
      return true;

    case "toggle_diff":
      if (cur.ui.mode !== "threads" || cur.ui.externalJobId || cur.ui.cloudSessionRef) return false;
      event.preventDefault();
      (deps.toggleDiffPanel ?? toggleThreadDiffPanel)(cur.ui.threadId);
      return true;

    case "open_split_thread":
      if (cur.ui.mode !== "bots" || deps.openSplitThread?.() !== true) return false;
      event.preventDefault();
      return true;

    case "toggle_browser":
      // GOAT 1 togglePreviewPanel (useRightPanelActions.ts:186-199): only where a built-in browser exists (desktop).
      if (cur.ui.mode !== "threads" || cur.ui.externalJobId || cur.ui.cloudSessionRef) return false;
      if (!(deps.toggleBrowser ?? toggleThreadBrowser)(cur.ui.threadId)) return false;
      event.preventDefault();
      return true;

    case "reopen_closed_view": {
      // GOAT 1 ReopenClosedViewShortcut.tsx:198-224: claimed only when something was closed; the reopened tab's thread
      // is shown (v1 navigates to it).
      if (cur.ui.mode !== "threads" || !(deps.hasClosedViews ?? hasClosedRightPanelViews)()) return false;
      event.preventDefault();
      if (event.repeat) return true;
      const reopened = (deps.reopenClosedView ?? reopenClosedRightPanelView)((threadId) => {
        const card = cur.cards[threadId];
        return { known: card !== undefined && card.archivedAt === null, hasWorkspace: card !== undefined && Boolean(effectiveThreadCwd(card)) };
      });
      if (reopened !== null && reopened !== cur.ui.threadId) deps.setUi({ mode: "threads", threadId: reopened, nativeAgent: null });
      return true;
    }

    case "close_active": {
      if (cur.ui.mode === "threads") {
        if ((deps.closeRightPanelTab ?? closeThreadRightPanelTab)(panelKeyOf(cur.ui))) {
          event.preventDefault();
          return true;
        }
        return false;
      }
      return closeBotRightPanel(cur, deps, event);
    }

    case "bot_tab": {
      // #6310: the shown bot's tab bar acts on its active tab. The first chat never closes, so the default Cmd/Ctrl+W
      // there keeps closing the right panel as before (a person's own botTab.close chord never does); any other command
      // with nothing to act on leaves the key alone.
      if (cur.ui.mode !== "bots") return false;
      if (runBotTabCommand(action.command)) {
        event.preventDefault();
        return true;
      }
      const defaultClose = action.command === "close" && (lookup.isDefaultCommandBinding?.("botTab.close") ?? false);
      return defaultClose ? closeBotRightPanel(cur, deps, event) : false;
    }

    case "stop_turn":
      if (stop) {
        stop();
      } else if (activeCard && canStopTurn) {
        void deps.client.command({ type: "stop_thread", threadId: activeCard.id, ...(activeCard.machine ? { machine: activeCard.machine } : {}) });
      } else {
        return false;
      }
      event.preventDefault();
      return true;

    case "toggle_persistence": {
      const target = persistenceActions.get(doc?.activeElement);
      if (!target || target !== persistenceActions.get(focus)) return false;
      event.preventDefault();
      target.choice.toggle();
      return true;
    }

    case "toggle_model_picker": {
      if (cur.ui.mode !== "threads" && cur.ui.mode !== "bots") return false;
      const handled = deps.toggleModelPicker
        ? deps.toggleModelPicker({ inSideChat: ctx.inSideChat })
        : requestToggleModelPicker({ inSideChat: ctx.inSideChat, doc });
      if (!handled) return false;
      event.preventDefault();
      return true;
    }

    case "previous_bot":
    case "next_bot":
    case "jump_bot": {
      const ids = homeBotOrder(cur.rows);
      const current = cur.ui.mode === "bots" ? cur.ui.botId : null;
      const target = action.type === "jump_bot" ? ids[action.index] : stepBotId(ids, current, action.type === "previous_bot" ? -1 : 1);
      if (!target) return false;
      event.preventDefault();
      deps.setUi({ mode: "bots", botId: target, panelThreadId: null });
      return true;
    }

    case "rename_thread": {
      if (!activeCard || !activeThreadId || activeCard.archivedAt != null) return false;
      if (activeCard.machine && deps.client.remoteThreadCommands?.() !== true) {
        notifyError(remoteActionDetail(webT("thread.rename.title"), activeCard.machine, deps.client.remoteThreadCommands?.()));
        return false;
      }
      const id = activeCard.machine ? threadKey(activeCard.id, activeCard.machine) : activeCard.id;
      event.preventDefault();
      void requestThreadRename(activeCard.title).then(async (title) => {
        if (title === null || title === activeCard.title.trim()) return;
        const result = await deps.client.command({ type: "rename_thread", threadId: id, title });
        if (!result.ok) notifyError(webT("thread.rename.failedTitle"), result.error?.message);
      }).catch((error: unknown) => notifyError(webT("thread.rename.failedTitle"), String(error)));
      return true;
    }

    case "previous_thread":
    case "next_thread": {
      if (cur.ui.mode !== "threads") return false;
      const visibleIds = resolveVisibleThreadIds(doc, cur);
      const targetId = resolveAdjacentThreadId({
        threadIds: visibleIds,
        currentThreadId: openRowKey(cur.ui),
        direction: action.type === "previous_thread" ? "previous" : "next",
      });
      if (!targetId) return false;
      event.preventDefault();
      deps.setUi(placeOfRow(targetId));
      return true;
    }

    case "toggle_pin_thread": {
      if (cur.ui.mode !== "threads" || !activeCard || activeCard.kind === "bot" || activeCard.archivedAt != null) {
        return false;
      }
      event.preventDefault();
      const unpinning = activeCard.pinnedAt != null;
      // A remote card: forwarded with its machine-scoped key when the host has remoteThreadCommands, refused otherwise.
      const cardThreadId = activeCard.machine ? threadKey(activeCard.id, activeCard.machine) : activeCard.id;
      if (activeCard.machine && deps.client.remoteThreadCommands?.() !== true) {
        notifyError(remoteActionDetail(unpinning ? webT("sidebar.row.unpinThread") : webT("thread.action.pin"), activeCard.machine, deps.client.remoteThreadCommands?.()));
        return true;
      }
      if (unpinning) {
        runWithThreadConfirmation({
          action: "unpin",
          key: activeCard.id,
          title: activeCard.title,
          settings: (deps.getThreadConfirmations ?? getThreadConfirmations)(),
          confirm: deps.confirmDialog ?? confirmDialog,
          isDialogActive: () => deps.confirmDialogActive ?? isConfirmDialogActive(),
          onConfirmed: () => {
            void deps.client.command({ type: "unpin_thread", threadId: cardThreadId }).then((result) => {
              if (!result.ok) {
                notifyError(webT("thread.action.unpinFailed"), result.error?.message);
              }
            });
          },
        });
        return true;
      }
      const orderKey = topOfPinnedRunOrderKey(pinnedOrderKeysFromCards(cur.cards));
      const cmd =
        orderKey !== null
          ? ({ type: "pin_thread", threadId: cardThreadId, orderKey } as const)
          : ({ type: "pin_thread", threadId: cardThreadId } as const);
      void deps.client.command(cmd).then((result) => {
        if (!result.ok) {
          notifyError(webT("thread.action.pinFailed"), result.error?.message);
        }
      });
      return true;
    }

    case "toggle_settle_thread": {
      if (cur.ui.mode !== "threads" || !activeCard || activeCard.kind === "bot" || activeCard.archivedAt != null) {
        return false;
      }
      event.preventDefault();
      const settled = activeCard.settledOverride === "settled";
      const settleThreadId = activeCard.machine ? threadKey(activeCard.id, activeCard.machine) : activeCard.id;
      if (activeCard.machine && deps.client.remoteThreadCommands?.() !== true) {
        notifyError(remoteActionDetail(settled ? webT("sidebar.row.reopen") : webT("sidebar.row.markDone"), activeCard.machine, deps.client.remoteThreadCommands?.()));
        return true;
      }
      const cmd = settled
        ? ({ type: "unsettle_thread", threadId: settleThreadId } as const)
        : ({ type: "settle_thread", threadId: settleThreadId } as const);
      void deps.client.command(cmd).then((result) => {
        if (!result.ok) {
          notifyError(
            settled ? webT("thread.action.reopenFailed") : webT("thread.action.settleFailed"),
            result.error?.message,
          );
        }
      });
      return true;
    }

    case "copy_thread_reference": {
      if ((cur.ui.mode !== "threads" && cur.ui.mode !== "bots") || !activeCard) {
        return false;
      }
      event.preventDefault();
      void (deps.copyThreadReference ?? copyThreadReferenceMarkdown)(activeCard);
      return true;
    }

    case "open_favorite_editor": {
      if (cur.ui.mode !== "threads" && cur.ui.mode !== "bots") return false;
      const target = resolveFavoriteEditorTarget(activeCard, cur.projects);
      if (!target) return false;
      const hasBridge = deps.hasFavoriteEditor ?? hasFavoriteEditorBridge;
      if (!hasBridge()) return false;
      event.preventDefault();
      void (deps.openFavoriteEditor ?? openPathInFavoriteEditor)(target.cwd, target.projectRoot);
      return true;
    }

    case "open_settings":
      event.preventDefault();
      deps.setUi({
        mode: "settings",
        settingsPath: cur.ui.settingsPath ?? SETTINGS_GENERAL_PATH,
        settingsSearch: {},
      });
      return true;

    case "toggle_shortcuts_help":
      if (!deps.toggleShortcutsHelp) return false;
      event.preventDefault();
      deps.toggleShortcutsHelp();
      return true;

    case "navigate_history": {
      const canStep = action.direction === "back" ? canGoBackInUiHistory() : canGoForwardInUiHistory();
      if (!canStep) return false;
      event.preventDefault();
      if (action.direction === "back") window.history.back();
      else window.history.forward();
      return true;
    }

    case "open_usage":
      event.preventDefault();
      deps.setUi({ mode: cur.ui.mode === "usage" ? "threads" : "usage" });
      return true;

    case "open_artifacts":
      event.preventDefault();
      deps.setUi({ mode: "artifacts" });
      return true;

    case "cycle_composer_host": {
      if (!isNewChatOpen(cur.ui)) return false;
      const trigger = findVisibleButton(doc, 'button[data-composer-shortcut~="composer.host"]:not(:disabled)', '[data-slot="composer-shell"]');
      if (!trigger || !trigger.closest('[data-new-thread-machine-picker]')) return false;
      event.preventDefault();
      trigger.dispatchEvent(new Event("goat2:cycle-composer-host", { bubbles: true }));
      return true;
    }

    case "open_inbox":
      event.preventDefault();
      deps.setUi({ mode: "inbox" });
      return true;

    case "next_needs_answer": {
      if (!doc || (cur.ui.mode !== "threads" && cur.ui.mode !== "bots")) return false;
      const panes = Array.from(doc.querySelectorAll<HTMLElement>("[data-goat2-composer]"));
      const focused = doc.activeElement;
      const splitArea = focused?.closest("[data-split-thread-pane], [data-split-main]");
      const current = panes.findIndex((pane) => pane.contains(focused) || splitArea?.contains(pane));
      const ordered = [...panes.slice(current + 1), ...panes.slice(0, current + 1)];
      for (const pane of ordered) {
        const drawer = pane.querySelector<HTMLElement>('[data-chat-composer-top-drawer="true"]');
        if (!drawer || drawer.closest('[inert], [hidden], [aria-hidden="true"]')) continue;
        const controls = drawer.querySelectorAll<HTMLElement>(
          'input:not(:disabled), textarea:not(:disabled), button:not(:disabled), [contenteditable="true"]',
        );
        const target = Array.from(controls).find((control) =>
          !control.closest('[hidden], [inert], [aria-hidden="true"]') &&
          (typeof control.checkVisibility !== "function" || control.checkVisibility({ visibilityProperty: true })),
        );
        if (!target) continue;
        target.focus();
        if (doc.activeElement !== target) continue;
        event.preventDefault();
        return true;
      }
      return false;
    }

    case "open_composer_control": {
      // GOAT 1 ChatComposer.tsx:3043-3061 openControl: the visible, enabled trigger of that control in the composer
      // the person is in (else the first composer showing it) gets focus and a click.
      const trigger = findVisibleButton(doc, `button[data-composer-shortcut~="${action.command}"]:not(:disabled)`, '[data-slot="composer-shell"]');
      if (!trigger) return false;
      event.preventDefault();
      trigger.focus({ preventScroll: true });
      trigger.click();
      return true;
    }

    case "steer_queued_message": {
      // GOAT 1 ChatView.tsx:2812 thread.steerQueuedMessage -> QueuedRunsControl.steerNext: steer the first queued
      // message of the active thread only (its Steer buttons carry its id while it runs); never another thread's.
      if (!activeThreadId || !doc) return false;
      // The strip carries the card's id; the active id of a thread on another machine is its machine-scoped key.
      const activeIds = new Set([activeThreadId, ...(activeCard ? [activeCard.id] : [])]);
      const steer = Array.from(doc.querySelectorAll<HTMLButtonElement>("button[data-queued-steer]:not(:disabled)")).find(
        (button) =>
          activeIds.has(button.getAttribute("data-queued-steer") ?? "") &&
          button.closest("[inert]") === null &&
          (typeof button.checkVisibility !== "function" || button.checkVisibility({ visibilityProperty: true })),
      );
      if (!steer) return false;
      event.preventDefault();
      steer.click();
      return true;
    }

    case "jump_slot": {
      // Cmd+1..9 is the inner sidebar's Nth item, top to bottom; the far-left rail has its own chord (jump_rail).
      if (cur.ui.mode === "threads") {
        // Spaces sit above Pinned and Priority, so they take the first slots.
        const spaces = visibleSpaceRows(doc);
        const space = spaces[action.index];
        if (space) {
          event.preventDefault();
          space.click();
          return true;
        }
        const targetId = resolveVisibleThreadIds(doc, cur)[action.index - spaces.length];
        if (!targetId) return false;
        event.preventDefault();
        deps.setUi(placeOfRow(targetId));
        return true;
      }
      if (cur.ui.mode === "bots") {
        const target = homeBotOrder(cur.rows)[action.index];
        if (!target) return false;
        event.preventDefault();
        deps.setUi({ mode: "bots", botId: target, panelThreadId: null });
        return true;
      }
      const item = innerSidebarJumpItems(doc)[action.index];
      if (!item) return false;
      event.preventDefault();
      item.click();
      return true;
    }

    case "jump_rail": {
      // Cmd+Option+1..9 (Ctrl+Alt+1..9 off macOS): the far-left rail's Nth destination, as Workspace numbers them.
      const target = railSlotElement(doc, action.index);
      if (!target) return false;
      event.preventDefault();
      target.click();
      return true;
    }
  }
}

/** v1 forwarded layout commands this dispatcher runs (browser/forwardedShortcuts.ts; rightPanel.new has its own
 * listener, useRightPanelNewShortcut.ts). */
const FORWARDED_COMMANDS: ReadonlySet<string> = new Set([
  "sidebar.toggle",
  "sidebar.toggleActivity",
  "sidebar.toggleSections",
  "rightPanel.toggle",
  "rightPanel.close",
  "rightPanel.toggleMaximized",
  "workspace.focusNext",
  "workspace.focusPrevious",
  "inbox.open",
  "workspace.nextNeedsAnswer",
  "view.reopenClosed",
  "settings.open",
  "shortcuts.help",
  ...RAIL_JUMP_KEYBINDING_COMMANDS,
]);

const FORWARDED_EVENT: DispatchableKeyboardEvent = {
  key: "",
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  preventDefault: () => undefined,
};

/**
 * Runs a chord the desktop forwarded out of a focused web page (a menu action named by its keybinding command, GOAT 1
 * ReopenClosedViewShortcut.tsx:218-222 and the chat route's menu actions @ 916b5ccc1b2) as if that command had been
 * pressed in the app: it goes through the same resolver, so the same guards hold (nothing acts behind an open dialog,
 * menu or the command palette; v1 drops a forwarded reopen while the palette is open). Other menu actions
 * (rightPanel.new, preview.*) have their own listeners; returns false for them.
 */
export function dispatchForwardedCommand(command: string, deps: DailyShortcutDispatchDeps): boolean {
  // Explicit native application menu clicks (DesktopApplicationMenu -> mainReady.ts) run
  // unconditionally even when focus is in a terminal or an overlay is open, matching GOAT 1
  // registerMenuAction("open-settings"). Keyboard chords and browser-preview forwarded chords
  // continue through the guarded shortcut resolver below.
  if (command === "open-settings") {
    deps.closeShortcutsHelp?.();
    deps.setUi({
      mode: "settings",
      settingsPath: deps.state.ui.settingsPath ?? SETTINGS_GENERAL_PATH,
      settingsSearch: {},
    });
    return true;
  }
  if (command === "reset-appearance") {
    // View > Reset Appearance to Default (Desktop, CmdOrCtrl+Alt+Shift+R): runs whatever is open or focused.
    void resetAppearanceToDefault();
    return true;
  }
  if (command === "open-shortcuts-help") {
    if (!deps.toggleShortcutsHelp) return false;
    deps.toggleShortcutsHelp();
    return true;
  }
  if (!FORWARDED_COMMANDS.has(command)) return false;
  return dispatchDailyShortcut(FORWARDED_EVENT, { ...deps, lookup: { resolveCommand: () => command } });
}
