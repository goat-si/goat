import { SummaryPreview } from "../CardPreview";
import { agentName as agentTitleName } from './agentTitle'
import { useEffect, useRef, useState, useSyncExternalStore, type RefObject } from 'react'
import type { AgentEntry } from './model'
import type { CommandResult, LogLine, TurnItem, ContentStreamKind } from '../host/wire'
import { useClient, useHostSelector, useOptionalHostClient, useThread } from '../host/HostProvider.tsx'
import { INITIAL_COMPUTER_USE_STATE } from '@goat2/client'
import { threadKey, threadKeyParts } from '../host/threadIdentity.ts'
import { useDesktopAgentCursor } from '../host/useDesktopAgentCursor.ts'
import { useComposerDock } from '../requests/useDock.tsx'
import { useWebLocale, useWebT, webT } from '../i18n/index.ts'; import { sendUnlessHeld } from '../composer/composerSendCheck.ts'
import { useV1Navigate } from '../surfaces.ts'
import { ModelChip, useThreadModelChange, type Selection } from '../providers/ModelChip.tsx'
import { useProviderEntries } from '../providers/context.tsx'
import { useProviderLock } from '../providers/lock.ts'
import { useMachineProviders } from '../providers/machineProviders.ts'
import { deriveHostRunStop, usePersistentComposerStop } from '../threads/usePersistentComposerStop.ts'
import { ComposerPrimaryActionButton } from '../composer/ComposerPrimaryActionButton.tsx'
import { useComposerLiveAction } from '../voice/useComposerLiveAction.ts'
import { interactionModeAvailable } from '../threads/planMode.ts'
import { AgentTranscript } from './AgentTranscript'
import { AgentRowStatus } from './AgentListRow'
import { WorkflowAgentFacts } from './WorkflowAgentFacts.tsx'
import {
  hasActiveComputerUseStrip,
  ThreadComputerUseStrip,
  V1ComposerEditor,
  V1ProviderSubagentRow,
  V1ThreadComposer,
  type V1ComposerEditorHandle,
} from '../surfaces.ts'
import type { MachineRef, RuntimeModeKnown, ServerProviderEntry, SubagentActivity } from '@goat2/contracts-rs'

function ListRosterIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <path d="M2.5 4.25h11M2.5 8h11M2.5 11.75h11" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
    </svg>
  )
}

function ChevronLeftIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <path d="M10 3.5 5.5 8l4.5 4.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

function ChevronRightIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

function ExternalLinkIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5M6.5 3.5H4a1.5 1.5 0 0 0-1.5 1.5v7A1.5 1.5 0 0 0 4 13.5h7a1.5 1.5 0 0 0 1.5-1.5V9.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

function StopSquareIcon() {
  return (
    <svg width="10" height="10" viewBox="0 0 12 12" aria-hidden="true" className="shrink-0">
      <rect x="2" y="2" width="8" height="8" rx="1.5" fill="currentColor" />
    </svg>
  )
}

export type AgentDetailData =
  /** task: the full recorded delegated task when the read returns it; the projected task can be bounded (native
   * summaries keep at most 200 UTF-16 units). subagentActivity: reply-only native transcript steps from get_turn_item. */
  | {
      kind: 'available';
      activity: string | null;
      finalResponse: string | null;
      task?: string | null;
      model?: string | null;
      durationMs?: number | null;
      subagentActivity?: SubagentActivity | null;
      thread?: {
        lines: readonly LogLine[];
        streaming: Readonly<Record<string, string>>;
        running: Readonly<Record<string, TurnItem>>;
        streamKinds: Readonly<Record<string, ContentStreamKind>>;
        cwd?: string | undefined;
        stopped?: boolean | undefined;
        /** Settled turns the host's replay folded, the pages loading them and the loader (Perf-R6a). */
        foldedTurns?: ReadonlyArray<{ readonly runId: string; readonly durationMs?: number | undefined }> | undefined;
        foldPages?: Readonly<Record<string, { readonly reqId: string | null; readonly error?: string | undefined }>> | undefined;
        onExpandFoldedTurn?: ((runId: string) => void) | undefined;
      };
    }
  | { kind: 'error'; message: string }
  | { kind: 'unavailable'; reason: string }
export type LoadAgentDetail = (agent: AgentEntry, signal: AbortSignal, onUpdate?: (data: AgentDetailData) => void) => Promise<AgentDetailData>

/** One name for an agent everywhere (rows, header, detail): agentTitle.ts uses the provider's name (Codex
 * agentNickname arrives as the item title) and otherwise the same stable derived nickname. */
export function agentName(agent: AgentEntry): string {
  return agentTitleName(agent, 0)
}
export function taskTitle(task: string | null): string {
  const title = (task ?? '').replace(/^(\s*\[[A-Z0-9_-]+\][^\n]*\n?)+/u, '').replace(/^This is one bounded delegated task[^.]*\.\s*/i, '').replace(/[#*_`\[\]]/g, '').trim().split(/(?<=[.!?])\s/)[0] ?? ''
  return title.length > 60 ? `${title.slice(0, 59).trimEnd()}…` : title
}

const NO_SUBSCRIBE = () => () => {}

interface AgentDetailDockedComposerProps {
  readonly agent: AgentEntry;
  readonly name: string;
  readonly childThreadTarget: string;
  readonly reason: string | null;
  readonly draft: string;
  readonly setDraft: (next: string) => void;
  readonly sending: boolean;
  readonly sendError: string | null;
  readonly editorRef: RefObject<V1ComposerEditorHandle | null>;
  readonly modelMeta: string;
  readonly canSend: boolean;
  readonly onSubmitMessage: (text: string) => Promise<void>;
  readonly onOpenComputerUseSettings?: () => void;
}

type AgentRemoteCuaCommand =
  | { readonly type: 'stop_computer_use'; readonly reason?: string; readonly machine: MachineRef }
  | { readonly type: 'resume_computer_use'; readonly machine: MachineRef };

function AgentDetailDockedComposer({
  agent,
  name,
  childThreadTarget,
  reason,
  draft,
  setDraft,
  sending,
  sendError,
  editorRef,
  modelMeta,
  canSend,
  onSubmitMessage,
  onOpenComputerUseSettings,
}: AgentDetailDockedComposerProps) {
  const tr = useWebT();
  const locale = useWebLocale();
  const navigate = useV1Navigate();
  const hostClient = useClient();
  const childThread = useThread(childThreadTarget);
  const childCard = useHostSelector((s) => s.state.cards[childThreadTarget], Object.is);
  const computerUseState = useHostSelector((s) => s.computerUseState ?? INITIAL_COMPUTER_USE_STATE, Object.is);
  const providerEntries = useProviderEntries();
  const dockThreadId = childCard?.id ?? agent.childThreadId ?? childThreadTarget;
  const cursorThreadKey = childCard ? threadKey(childCard.id, childCard.machine) : childThreadTarget;
  const desktopCursor = useDesktopAgentCursor(hostClient, cursorThreadKey);
  const [cuaError, setCuaError] = useState<string | null>(null);
  const [modePending, setModePending] = useState<{ threadId: string; mode: RuntimeModeKnown } | null>(null);
  const [interactionPending, setInteractionPending] = useState<{ threadId: string; mode: 'default' | 'plan' } | null>(null);
  const [remoteCuaStop, setRemoteCuaStop] = useState<{
    readonly scopeKey: string;
    readonly reason: string | null;
    readonly stoppedAt: number;
  } | null>(null);
  const returningToBotRef = useRef(false);
  const hasEngine = childCard?.engine !== undefined;
  const isRemoteThread = childCard?.machine != null || threadKeyParts(childThreadTarget) !== null;
  const hasRemoteStatusApi = typeof (hostClient as { remoteThreadCommands?: unknown }).remoteThreadCommands === 'function';
  const remoteCommandsSupported = useSyncExternalStore(
    hasRemoteStatusApi ? (onChange) => hostClient.watchHostStatus(() => onChange()) : NO_SUBSCRIBE,
    hasRemoteStatusApi ? () => hostClient.remoteThreadCommands() === true : () => false,
    () => false,
  );
  const remoteLocked = Boolean(childCard?.machine && !remoteCommandsSupported);
  const childMachineProviders = useMachineProviders(hasEngine && childCard?.machine ? childCard.machine : null);
  const providerLock = useProviderLock(hasEngine ? childCard : null);
  const modelChange = useThreadModelChange(
    hasEngine ? childCard.id : null,
    childCard?.engine?.modelSelection,
    childCard?.machine,
  );
  const displayedSelection = hasEngine ? (modelChange.selection ?? childCard.engine.modelSelection) : null;
  const handleChildModelChange = modelChange.change
    ? (next: Selection) => {
        modelChange.change?.(next);
      }
    : null;

  const childFenced = Boolean(childCard?.fenced);
  const childActiveRunId = childCard?.activeRunId ?? childThread.activeRunId ?? agent.runId;
  const childRunning = !childFenced && (agent.lifecycle === 'running' || Boolean(childActiveRunId));
  const childProviderEntries = childCard?.machine ? childMachineProviders.entries : providerEntries;
  const childProviderEntry =
    childCard?.engine?.providerInstanceId
      ? (childProviderEntries?.find((entry) => entry.instanceId === childCard.engine.providerInstanceId) ?? null)
      : null;
  const childProviderDriver = childProviderEntry?.driver ?? childCard?.engineRef?.driver ?? null;
  const stopState = usePersistentComposerStop({
    threadKey: cursorThreadKey,
    rawThreadId: childCard?.id ?? agent.childThreadId ?? null,
    activeRunId: childActiveRunId,
    running: childRunning,
    fenced: childFenced,
    providerDriver: childProviderDriver,
    providerEntry: childProviderEntry,
    onStop: () =>
      childCard
        ? hostClient.command({
            type: 'stop_thread',
            threadId: childCard.id,
            ...(childCard.machine ? { machine: childCard.machine } : {}),
          })
        : Promise.resolve({ ok: false }),
  });
  const hostRunStop = deriveHostRunStop({
    card: childCard,
    activeRunId: childActiveRunId,
    running: childRunning,
    fenced: childFenced,
    providerDriver: childProviderDriver,
    providerEntry: childProviderEntry,
  });
  const activeRunStop =
    hostRunStop !== null
      ? stopState.runStop?.state === 'unresponsive' &&
        stopState.runStop.runId === hostRunStop.runId &&
        hostRunStop.state !== 'unresponsive'
        ? { ...hostRunStop, state: 'unresponsive' as const }
        : hostRunStop
      : stopState.runStop;
  const effectiveStopButton = {
    isStopping:
      activeRunStop?.state === 'unresponsive'
        ? false
        : stopState.isStopping || hostRunStop?.state === 'stopping',
    requestStop:
      hostRunStop?.state === 'unresponsive' && childCard
        ? () =>
            void hostClient.command({
              type: 'stop_thread',
              threadId: childCard.id,
              ...(childCard.machine ? { machine: childCard.machine } : {}),
            })
        : stopState.requestStop,
  };

  const activeModePending =
    hasEngine && modePending !== null && modePending.threadId === childCard.id && modePending.mode !== childCard.engine.runtimeMode
      ? modePending
      : null;
  const runtimeMode = hasEngine
    ? (activeModePending?.mode ?? childCard.engine.runtimeMode)
    : undefined;
  const changeRuntimeMode = (mode: RuntimeModeKnown) => {
    if (!hasEngine || !childCard || mode === runtimeMode) return;
    const threadId = childCard.id;
    setModePending({ threadId, mode });
    void hostClient
      .command({
        type: 'change_thread',
        threadId,
        runtimeMode: mode,
        ...(childCard.machine ? { machine: childCard.machine } : {}),
      })
      .then((r) => {
        if (!r.ok) {
          setModePending((prev) => (prev?.threadId === threadId && prev.mode === mode ? null : prev));
        }
      });
  };

  const activeEntries = childCard?.machine ? childMachineProviders.entries : providerEntries;
  const planModeEnabled =
    hasEngine &&
    interactionModeAvailable({
      bot: childCard.kind === 'bot',
      remote: Boolean(childCard.machine),
      supported: activeEntries?.find((p) => p.instanceId === displayedSelection?.instanceId)?.planMode?.supported === true,
    });
  const effectiveCardInteractionMode = childCard?.interactionMode === 'plan' ? 'plan' : 'default';
  const activeInteractionPending =
    hasEngine &&
    interactionPending !== null &&
    interactionPending.threadId === childCard.id &&
    interactionPending.mode !== effectiveCardInteractionMode
      ? interactionPending
      : null;
  const interactionMode: 'default' | 'plan' = !planModeEnabled
    ? 'default'
    : (activeInteractionPending?.mode ?? effectiveCardInteractionMode);
  const changeInteractionMode = (mode: 'default' | 'plan') => {
    if (!planModeEnabled || !childCard || mode === interactionMode) return;
    const threadId = childCard.id;
    setInteractionPending({ threadId, mode });
    void hostClient
      .command({
        type: 'change_thread',
        threadId,
        interactionMode: mode,
        ...(childCard.machine ? { machine: childCard.machine } : {}),
      })
      .then((r) => {
        if (!r.ok) {
          setInteractionPending((prev) => (prev?.threadId === threadId && prev.mode === mode ? null : prev));
        }
      });
  };

  const cuaScopeKey = childCard?.machine
    ? `${cursorThreadKey}:${childCard.machine.nodeId}`
    : cursorThreadKey;
  const effectiveCuaStop = !isRemoteThread
    ? computerUseState
    : remoteCuaStop !== null && remoteCuaStop.scopeKey === cuaScopeKey
      ? {
          emergencyStopped: true,
          reason: remoteCuaStop.reason,
          stoppedAt: remoteCuaStop.stoppedAt,
        }
      : { emergencyStopped: false, reason: null, stoppedAt: null };
  const openComputerUseSettings =
    onOpenComputerUseSettings ??
    (() => {
      void navigate({
        to: '/settings/computer-use',
        ...(childCard?.machine ? { search: { scopeMachine: childCard.machine.nodeId } as never } : {}),
      });
    });
  const dock = useComposerDock({
    threadId: dockThreadId,
    ...(childCard?.machine ? { machine: childCard.machine } : {}),
    draftScope: childThreadTarget,
    openRequests: childThread.openRequests,
    requestItems: childThread.requestItems,
    hasOlder: childThread.hasOlder,
    draft,
    setDraft,
    botName: name,
    onOpenComputerUseSettings: openComputerUseSettings,
    locale,
  });
  const sendCuaControl = async (action: 'stop' | 'resume', stopReason?: string): Promise<CommandResult> => {
    const targetMachine = childCard?.machine;
    const targetScopeKey = cuaScopeKey;
    if (targetMachine) {
      const trimmedReason = stopReason !== undefined && stopReason.trim().length > 0 ? stopReason.trim() : undefined;
      const frame: AgentRemoteCuaCommand =
        action === 'stop'
          ? { type: 'stop_computer_use', ...(trimmedReason !== undefined ? { reason: trimmedReason } : {}), machine: targetMachine }
          : { type: 'resume_computer_use', machine: targetMachine };
      const result = await (hostClient as unknown as { command(body: AgentRemoteCuaCommand): Promise<CommandResult> }).command(frame);
      if (result.ok) {
        if (action === 'stop') {
          setRemoteCuaStop({
            scopeKey: targetScopeKey,
            reason: trimmedReason ?? null,
            stoppedAt: Date.now(),
          });
        } else {
          setRemoteCuaStop((prev) => (prev?.scopeKey === targetScopeKey ? null : prev));
        }
      }
      return result;
    }
    return action === 'stop' ? hostClient.stopComputerUse(stopReason) : hostClient.resumeComputerUse();
  };
  const showCuaStrip = hasActiveComputerUseStrip({
    emergencyStopped: effectiveCuaStop.emergencyStopped,
    cursorPhase: desktopCursor?.phase ?? null,
    cursorTargetId: desktopCursor?.targetId ?? null,
    cursorNeedsYou: desktopCursor?.needsYou === true,
    dockState: dock.cuaState,
  });
  const handleReturnToBot = async () => {
    if (returningToBotRef.current) return;
    returningToBotRef.current = true;
    setCuaError(null);
    // The flag clears on every path right where finally would (React Compiler cannot lower try/finally).
    try {
      if (dock.resumeComputerUsePause) {
        await dock.resumeComputerUsePause();
      } else {
        const openHandoff = childThread.openRequests.find((req) => req.kind === 'handoff');
        if (hostClient && openHandoff) {
          const result = await hostClient.command({
            type: 'resolve_request',
            threadId: dockThreadId,
            requestId: openHandoff.requestId,
            outcome: 'accept',
            ...(childCard?.machine ? { machine: childCard.machine } : {}),
          });
          if (result.ok) hostClient.clearThreadAgentCursor(cursorThreadKey);
          else setCuaError(result.error?.message ?? webT('cua.returnToBot.failed', undefined, locale));
        } else if (effectiveCuaStop.emergencyStopped) {
          const result = await sendCuaControl('resume');
          if (result.ok) hostClient?.clearThreadAgentCursor(cursorThreadKey);
          else setCuaError(result.error?.message ?? webT('cua.returnToBot.failed', undefined, locale));
        } else {
          setCuaError(webT('cua.returnToBot.noActiveHandoff', undefined, locale));
        }
      }
    } catch (error) {
      returningToBotRef.current = false;
      throw error;
    }
    returningToBotRef.current = false;
  };
  const submitWithDock = async () => {
    const text = (editorRef.current?.getValue() ?? draft).trim();
    const shouldSend = await dock.beforeSend(text);
    if (!shouldSend) return;
    await onSubmitMessage(text);
  };
  const hasRunningDraft = draft.trim().length > 0;
  const stopRequested = effectiveStopButton.isStopping || activeRunStop !== null;
  const showStop = Boolean(childRunning && childCard && (!hasRunningDraft || stopRequested));
  const liveAction = useComposerLiveAction({
    scopeKey: `agent:${agent.key}`,
    mode: 'thread_live',
    threadId: childCard?.id,
    contextLabel: name,
    disabled: Boolean(reason) || dock.inputDisabled || sending || dock.active !== null,
    hasAnyDraftOrAttachment: hasRunningDraft,
    showStop,
  });
  const primaryAction = (
    <ComposerPrimaryActionButton
      mode={liveAction.mode}
      canSend={canSend && !dock.inputDisabled}
      nativeDisabled
      sendAriaLabel={tr('agents.detail.send')}
      onSend={() => sendUnlessHeld(editorRef, undefined, () => void submitWithDock())}
      stop={effectiveStopButton}
      stopDataAttrs={{ 'data-stop': '' }}
      liveMode={liveAction.liveMode}
      liveAriaLabel={liveAction.liveAriaLabel}
      liveTitle={liveAction.liveTitle}
      onLivePrepare={liveAction.onLivePrepare}
      onLiveAction={liveAction.onLiveAction}
    />
  );
  const errorText = dock.error ?? cuaError ?? sendError;
  const cuaStrip = showCuaStrip ? (
    <ThreadComputerUseStrip
      emergencyStopped={effectiveCuaStop.emergencyStopped}
      emergencyReason={effectiveCuaStop.reason}
      stoppedAt={effectiveCuaStop.stoppedAt}
      cursorPhase={desktopCursor?.phase ?? null}
      cursorTargetId={desktopCursor?.targetId ?? null}
      cursorNeedsYou={desktopCursor?.needsYou === true}
      dockState={dock.cuaState}
      hasActiveDockDrawer={dock.active !== null}
      botName={name || desktopCursor?.label || null}
      onStopComputerUse={(stopReason) => sendCuaControl('stop', stopReason)}
      onResumeComputerUse={() => sendCuaControl('resume')}
      onReturnToBot={() => void handleReturnToBot()}
      {...(dock.resumeComputerUsePause ? { onResumePause: dock.resumeComputerUsePause } : {})}
      onOpenSettings={openComputerUseSettings}
      locale={locale}
    />
  ) : null;
  const statusStrip =
    cuaStrip || errorText ? (
      <div className="flex w-full flex-col gap-1">
        {errorText ? <p role="alert" className="px-1 text-xs text-destructive">{errorText}</p> : null}
        {cuaStrip}
      </div>
    ) : undefined;
  const pickerNode = hasEngine && childCard ? (
    <ModelChip
      selection={displayedSelection}
      onChange={remoteLocked ? null : handleChildModelChange}
      label={childCard.title || name}
      error={modelChange.error}
      applying={modelChange.applying}
      handoffReady={Boolean(childCard.handoffPending && !childRunning)}
      switchingStopsTurn={childRunning}
      locked={providerLock}
      {...(childCard.machine
        ? {
            machine: childCard.machine,
            entriesOverride: childMachineProviders.entries,
            ...(remoteLocked
              ? {
                  lockedReason: [
                    webT('modelChip.remoteLocked', { machine: childCard.machine.name || childCard.machine.nodeId }, locale),
                    childMachineProviders.error,
                  ]
                    .filter(Boolean)
                    .join(' '),
                }
              : {}),
          }
        : {})}
    />
  ) : modelMeta ? (
    <span data-agent-composer-model="" className="min-w-0 truncate text-xs text-muted-foreground">
      {modelMeta}
    </span>
  ) : null;
  return (
    <V1ThreadComposer
      variant="thread"
      showAttach={false}
      providerUsage={null}
      statusStrip={statusStrip}
      drawer={dock.drawer}
      input={
        <V1ComposerEditor
          ref={editorRef} secretDestination={childThreadTarget}
          value={draft}
          placeholder={dock.placeholder ?? reason ?? tr('agents.detail.messagePlaceholder', { name })}
          ariaLabel={tr('agents.detail.messageAria', { name })}
          disabled={Boolean(reason) || dock.inputDisabled}
          isRunning={childRunning && dock.active !== 'question'}
          enableInlineChips={false}
          onChange={dock.onInput}
          onSubmit={() => sendUnlessHeld(editorRef, undefined, () => void submitWithDock())}
        />
      }
      picker={pickerNode}
      {...(runtimeMode !== undefined ? { runtimeMode, onRuntimeModeChange: remoteLocked ? null : changeRuntimeMode } : {})}
      interactionMode={interactionMode}
      showInteractionModeToggle={planModeEnabled}
      onToggleInteractionMode={() => changeInteractionMode(interactionMode === 'plan' ? 'default' : 'plan')}
      voice={reason || dock.inputDisabled ? undefined : { scopeKey: `agent:${agent.key}`, disabled: sending, onTranscript: (text) => editorRef.current?.insertTextAtCursor(text) }}
      send={dock.primary ?? primaryAction}
    />
  );
}

export function AgentDetail({ agent, visible, loadDetail, onBack, onOpenThread, onFullView, sendMessage, onStop, stopping = false, onOpenComputerUseSettings, nativeMain = false, provider = null, agentCount, agentIndex, onPreviousAgent, onNextAgent }: {
  agent: AgentEntry; visible: boolean; loadDetail: LoadAgentDetail; onBack: () => void; onOpenThread: (threadId: string) => void; onFullView?: () => void; sendMessage?: (threadId: string, text: string) => Promise<void>; onStop?: () => void; stopping?: boolean; onOpenComputerUseSettings?: () => void; nativeMain?: boolean; provider?: ServerProviderEntry | null; agentCount?: number; agentIndex?: number; onPreviousAgent?: (() => void) | undefined; onNextAgent?: (() => void) | undefined
}) {
  const tr = useWebT()
  const hostClient = useOptionalHostClient()
  const [state, setState] = useState<{ kind: 'loading' } | { kind: 'error'; message: string } | AgentDetailData>({ kind: 'loading' })
  const [scrollToEndDock, setScrollToEndDock] = useState<HTMLDivElement | null>(null)
  const [draft, setDraft] = useState('')
  const [sending, setSending] = useState(false)
  const sendingRef = useRef(false)
  const editorRef = useRef<V1ComposerEditorHandle | null>(null)
  const [sendError, setSendError] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const loadedTargetRef = useRef<{ target: string; available: boolean }>({ target: '', available: false })
  const childThreadTarget = agent.viewThreadId ?? agent.childThreadId
  useEffect(() => {
    if (!visible) return
    // A workflow's agent has no item. Its snapshot facts stay up while a transcript is asked for.
    const member = agent.workflowKey !== undefined
    const target = JSON.stringify([agent.key, agent.runId, agent.origin, agent.itemId, childThreadTarget, attempt])
    if (!agent.canOpenDetail || (agent.origin === 'provider_native' && !agent.itemId && !(member && agent.subagentId)) || (agent.origin === 'app_owned' && !childThreadTarget)) {
      loadedTargetRef.current = { target, available: false }
      setState({ kind: 'unavailable', reason: agent.origin === 'provider_native' ? tr('agents.detail.unavailableNative') : tr('agents.detail.unavailableDefault') })
      return
    }
    const keepCurrent = loadedTargetRef.current.target === target && loadedTargetRef.current.available
    const controller = new AbortController()
    let updated = false
    if (!keepCurrent) {
      loadedTargetRef.current = { target, available: false }
      setState({ kind: 'loading' })
    }
    const apply = (data: AgentDetailData) => {
      loadedTargetRef.current = { target, available: member || data.kind === 'available' }
      setState(data)
    }
    Promise.resolve().then(() => loadDetail(agent, controller.signal, data => { if (!controller.signal.aborted) { updated = true; apply(data) } })).then(
      data => { if (!controller.signal.aborted && !updated) apply(data) },
      error => {
        if (controller.signal.aborted) return
        if (!keepCurrent) {
          loadedTargetRef.current = { target, available: false }
          setState({ kind: 'error', message: error instanceof Error ? error.message : String(error) })
        }
      },
    )
    return () => controller.abort()
  }, [agent.key, agent.runId, agent.origin, agent.itemId, childThreadTarget, agent.canOpenDetail, agent.origin === 'provider_native' ? agent.updatedAt : null, agent.origin === 'provider_native' ? agent.lifecycle : null, visible, loadDetail, attempt])
  const name = agentName(agent)
  const reason = agent.origin === 'provider_native'
    ? (agent.lifecycle === 'done' ? tr('agents.detail.subagentFinished') : tr('agents.detail.cannotMessageYet'))
    : !childThreadTarget || !sendMessage ? tr('agents.detail.messagingUnavailable') : null
  const submitText = async (rawText?: string) => {
    const text = (rawText ?? editorRef.current?.getValue() ?? draft).trim()
    if (!text || reason || !childThreadTarget || !sendMessage || sendingRef.current) return
    sendingRef.current = true
    setSending(true)
    setSendError(null)
    try {
      await sendMessage(childThreadTarget, text)
      setDraft(current => current.trim() === text ? '' : current)
      if (editorRef.current && editorRef.current.getValue().trim() === text) {
        editorRef.current.setValue('')
      }
    }
    catch (error) {
      // Inline cleanup as finally did, also when reporting the error throws (React Compiler cannot lower finally).
      try { setSendError(error instanceof Error ? error.message : String(error)) }
      catch (reportError) { sendingRef.current = false; setSending(false); throw reportError }
    }
    sendingRef.current = false
    setSending(false)
  }
  const submit = () => sendUnlessHeld(editorRef, undefined, () => void submitText())
  const showStepper = (agentCount === undefined || agentCount > 1) && (onPreviousAgent !== undefined || onNextAgent !== undefined)
  const canSend = !reason && !sending && draft.trim().length > 0
  const hydratedModel = (state.kind === 'available' ? state.model : null) ?? agent.model
  const hydratedDurationMs = state.kind === 'available' ? (state.durationMs ?? null) : null
  const modelMeta = [hydratedModel, agent.effort].filter(Boolean).join(' · ')
  const task = taskTitle(agent.task)
  const role = agent.origin === 'provider_native' ? (agent.driver === 'codex' ? tr('agents.detail.codexSubagent') : tr('agents.detail.providerSubagent')) : tr('agents.detail.goatThread')
  const providerName = provider?.displayName?.trim() || provider?.accountName?.trim() || null
  const meta = [role, providerName && !role.toLowerCase().includes(providerName.toLowerCase()) ? providerName : null, hydratedModel, agent.effort, agent.remotePeerLabel ?? null].filter(Boolean).join(' · ')
  const nativeStartedMs =
    agent.createdAt ??
    (agent.updatedAt !== null && hydratedDurationMs !== null && hydratedDurationMs > 0
      ? Math.max(0, agent.updatedAt - hydratedDurationMs)
      : null)
  const nativeCompletedMs =
    agent.lifecycle === 'running'
      ? null
      : nativeStartedMs !== null && hydratedDurationMs !== null && hydratedDurationMs > 0
        ? nativeStartedMs + hydratedDurationMs
        : agent.updatedAt
  const composerStatusStrip = sendError
    ? <p role="alert" className="px-1 text-xs text-destructive">{sendError}</p>
    : undefined
  const fallbackLiveAction = useComposerLiveAction({
    scopeKey: `agent:${agent.key}`,
    mode: 'thread_live',
    threadId: agent.childThreadId ?? undefined,
    contextLabel: name,
    disabled: Boolean(reason) || sending,
    hasAnyDraftOrAttachment: draft.trim().length > 0,
    showStop: false,
  })
  const sendButton = (
    <ComposerPrimaryActionButton
      mode={fallbackLiveAction.mode}
      canSend={canSend}
      nativeDisabled
      sendAriaLabel={tr('agents.detail.send')}
      onSend={submit}
      liveMode={fallbackLiveAction.liveMode}
      liveAriaLabel={fallbackLiveAction.liveAriaLabel}
      liveTitle={fallbackLiveAction.liveTitle}
      onLivePrepare={fallbackLiveAction.onLivePrepare}
      onLiveAction={fallbackLiveAction.onLiveAction}
    />
  )
  const nativeStopAction =
    agent.origin === 'provider_native' && agent.canStop && onStop ? (
      <button
        type="button"
        data-native-agent-stop=""
        disabled={stopping}
        onClick={onStop}
        aria-label={tr('agents.stopAgent', { name })}
        className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md border border-border bg-background px-2 text-xs font-medium text-foreground transition-colors hover:bg-accent outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:cursor-default disabled:opacity-50"
      >
        <StopSquareIcon />
        <span>{tr('sidebar.childMenu.stop')}</span>
      </button>
    ) : undefined
  return <section aria-label={tr('agents.detail.sectionAria')} style={{ containerType: 'inline-size' }} className="flex min-h-0 min-w-0 flex-1 flex-col bg-background">
    {!nativeMain && <header className="flex min-h-10 shrink-0 items-start justify-between gap-2 border-b border-border px-3 py-2 text-sm">
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-x-2 @max-[420px]:flex-wrap">
          <h2 className="min-w-0 truncate text-sm font-medium leading-5 text-foreground">{name}</h2>
          <span data-agent-detail-status="" className="shrink-0"><AgentRowStatus agent={agent} /></span>
        </div>
        {task && task !== name && <p data-agent-detail-task="" className="truncate text-xs leading-4 text-foreground/80">{task}</p>}
        <p data-agent-detail-meta="" className="truncate text-xs leading-4 text-muted-foreground">{meta}</p>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {showStepper && (
          <div className="flex items-center gap-0.5" role="group" aria-label={tr('agents.detail.navAria')}>
            {agentIndex !== undefined && agentCount !== undefined && (
              <>
                <span aria-live="polite" className="sr-only">{tr('agents.detail.position', { index: agentIndex + 1, count: agentCount })}</span>
                <span aria-hidden="true" className="px-1 text-center text-xs tabular-nums text-muted-foreground" data-agent-stepper-position="">{agentIndex + 1}/{agentCount}</span>
              </>
            )}
            <button
              type="button"
              aria-label={tr('agents.detail.previous')}
              disabled={!onPreviousAgent}
              onClick={() => onPreviousAgent?.()}
              className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
            >
              <ChevronLeftIcon />
            </button>
            <button
              type="button"
              aria-label={tr('agents.detail.next')}
              disabled={!onNextAgent}
              onClick={() => onNextAgent?.()}
              className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
            >
              <ChevronRightIcon />
            </button>
          </div>
        )}
        {onFullView && (
          <button
            type="button"
            aria-label={tr('agents.detail.fullView')}
            className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring"
            onClick={onFullView}
          >
            <span>{tr('agents.detail.fullView')}</span>
            <ExternalLinkIcon />
          </button>
        )}
        <button
          type="button"
          aria-label={tr('agents.detail.back')}
          className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring"
          onClick={onBack}
        >
          <ListRosterIcon />
        </button>
      </div>
    </header>}
    {agent.workflowKey !== undefined && state.kind !== 'available' && <WorkflowAgentFacts agent={agent} />}
    {agent.workflowKey === undefined && state.kind === 'loading' && (
      <div
        role="status"
        aria-label={tr('agents.detail.loadingAria')}
        data-agent-detail-skeleton=""
        className="flex-1 space-y-3 p-4 text-sm"
      >
        <span className="sr-only">{tr('agents.detail.loadingSr')}</span>
        <div className="space-y-1.5">
          <span aria-hidden="true" className="block h-3.5 w-1/4 animate-pulse rounded-sm bg-muted" />
          <span aria-hidden="true" className="block h-3 w-full animate-pulse rounded-sm bg-muted" />
          <span aria-hidden="true" className="block h-3 w-5/6 animate-pulse rounded-sm bg-muted" />
        </div>
        <div className="space-y-1.5 pt-1">
          <span aria-hidden="true" className="block h-3.5 w-1/3 animate-pulse rounded-sm bg-muted" />
          <span aria-hidden="true" className="block h-3 w-11/12 animate-pulse rounded-sm bg-muted" />
          <span aria-hidden="true" className="block h-3 w-2/3 animate-pulse rounded-sm bg-muted" />
        </div>
      </div>
    )}
    {agent.workflowKey === undefined && state.kind === 'unavailable' && <div className="flex-1 overflow-y-auto p-4 text-sm text-muted-foreground"><p>{state.reason}</p><dl className="mt-3 space-y-3"><div><dt className="font-medium text-foreground">{tr('agents.detail.delegatedTask')}</dt><dd className="whitespace-pre-wrap">{agent.task || tr('agents.detail.noTaskRecorded')}</dd></div>{agent.summary && <div><dt className="font-medium text-foreground">{tr('agents.detail.lastUpdate')}</dt><dd className="whitespace-pre-wrap"><SummaryPreview text={agent.summary} /></dd></div>}</dl></div>}
    {agent.workflowKey === undefined && state.kind === 'error' && <p className="flex-1 p-4 text-sm" role="alert">{tr('agents.detail.loadError', { message: state.message })} <button type="button" className="rounded-sm underline outline-none focus-visible:ring-1 focus-visible:ring-ring" onClick={() => setAttempt(n => n + 1)}>{tr('agents.detail.retry')}</button></p>}
    {state.kind === 'available' && <AgentTranscript agent={agent} data={state} onOpenThread={onOpenThread} scrollToEndDock={nativeMain ? null : scrollToEndDock} />}
    {/* A fixed band between the timeline and the composer, where the Scroll to end pill shows, never on the timeline's
      * text. GOAT 1 keeps the same air above its composer (MessagesTimeline TimelineListFooter h-4 + composer overlay pt-2,
      * pill at clearance + 4: ChatView.tsx:3615-3635 @ 916b5ccc1b2); a fixed height keeps the timeline from resizing (and
      * re-following to the end) when the pill appears. */}
    {!nativeMain && <div ref={setScrollToEndDock} data-agent-scroll-to-end-dock="" className="h-8 shrink-0" />}
    {/* GOAT 1 shows a provider-native subagent's ProviderSubagentBar where the composer goes (ChatView.tsx:1821-1823,
      * 3680-3700 @ 916b5ccc1b2): it runs on its own and takes no messages. */}
    {!nativeMain && agent.origin !== 'provider_native' && (
      hostClient && childThreadTarget ? (
        <AgentDetailDockedComposer
          agent={agent}
          name={name}
          childThreadTarget={childThreadTarget}
          reason={reason}
          draft={draft}
          setDraft={setDraft}
          sending={sending}
          sendError={sendError}
          editorRef={editorRef}
          modelMeta={modelMeta}
          canSend={canSend}
          onSubmitMessage={submitText}
          {...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {})}
        />
      ) : (
        <V1ThreadComposer
          variant="thread"
          showAttach={false}
          providerUsage={null}
          statusStrip={composerStatusStrip}
          input={
            <V1ComposerEditor
              ref={editorRef} secretDestination={childThreadTarget}
              value={draft}
              placeholder={reason ?? tr('agents.detail.messagePlaceholder', { name })}
              ariaLabel={tr('agents.detail.messageAria', { name })}
              disabled={Boolean(reason)}
              isRunning={agent.lifecycle === 'running'}
              enableInlineChips={false}
              onChange={setDraft}
              onSubmit={submit}
            />
          }
          picker={modelMeta ? <span data-agent-composer-model="" className="min-w-0 truncate text-xs text-muted-foreground">{modelMeta}</span> : null}
          voice={reason ? undefined : { scopeKey: `agent:${agent.key}`, disabled: sending, onTranscript: (text) => editorRef.current?.insertTextAtCursor(text) }}
          send={sendButton}
        />
      )
    )}
    {(nativeMain || agent.origin === 'provider_native') && <div data-agent-provider-bar="" className={nativeMain ? 'border-t border-border px-4 pb-3' : 'px-3 pb-3'} style={{ containerType: 'inline-size', containerName: 'composer-surface' }}>
      {nativeMain && <p className="px-5 pt-2 text-xs text-muted-foreground">{reason}</p>}
      <V1ProviderSubagentRow
        provider={provider}
        showInstanceBadge={false}
        modelLabel={hydratedModel ?? tr('agents.detail.modelNotReported')}
        effortLabel={agent.effort}
        status={{
          status: agent.lifecycle === 'done' ? 'completed' : agent.lifecycle === 'queued' ? 'pending' : agent.lifecycle === 'unknown' ? 'idle' : agent.lifecycle,
          startedAt: nativeStartedMs === null ? null : new Date(nativeStartedMs).toISOString(),
          completedAt: nativeCompletedMs === null ? null : new Date(nativeCompletedMs).toISOString(),
        }}
        actions={nativeStopAction}
        onOpenParent={nativeMain ? onBack : null}
      />
    </div>}
  </section>
}
