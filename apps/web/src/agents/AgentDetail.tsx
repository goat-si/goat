import { agentName as agentTitleName } from './agentTitle'
import { useEffect, useRef, useState, type ReactNode, type RefObject } from 'react'
import type { AgentEntry } from './model'
import type { CommandResult, LogLine, TurnItem, ContentStreamKind } from '../host/wire'
import { useClient, useHostSelector, useOptionalHostClient, useThread } from '../host/HostProvider.tsx'
import { INITIAL_COMPUTER_USE_STATE } from '../host/client.ts'
import { threadKey, threadKeyParts } from '../host/threadIdentity.ts'
import { useDesktopAgentCursor } from '../host/useDesktopAgentCursor.ts'
import { useComposerDock } from '../requests/useDock.tsx'
import { useWebLocale, useWebT, webT } from '../i18n/index.ts'
import { useNavigate } from '../v1/seam/npm/tanstack-react-router'
import { AgentTranscript } from './AgentTranscript'
import { AgentAvatar } from './AgentAvatar'
import { AgentRowStatus } from './AgentListRow'
import {
  hasActiveComputerUseStrip,
  ThreadComputerUseStrip,
  V1ComposerEditor,
  V1ProviderSubagentRow,
  V1ThreadComposer,
  type V1ComposerEditorHandle,
} from '@v1/surfaces'
import type { MachineRef, ServerProviderEntry, SubagentActivity } from '@goat2/contracts-rs'

function ArrowLeftIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <path d="M10.5 3.5 6 8l4.5 4.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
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
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5M6.5 3.5H4a1.5 1.5 0 0 0-1.5 1.5v7A1.5 1.5 0 0 0 4 13.5h7a1.5 1.5 0 0 0 1.5-1.5V9.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

export type AgentDetailData =
  /** task: the full recorded delegated task when the read returns it; the projected task can be bounded (native
   * summaries keep at most 200 UTF-16 units). subagentActivity: reply-only native transcript steps from get_turn_item. */
  | { kind: 'available'; activity: string | null; finalResponse: string | null; task?: string | null; subagentActivity?: SubagentActivity | null; thread?: { lines: readonly LogLine[]; streaming: Readonly<Record<string, string>>; running: Readonly<Record<string, TurnItem>>; streamKinds: Readonly<Record<string, ContentStreamKind>>; cwd?: string | undefined; stopped?: boolean | undefined } }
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
  const navigate = useNavigate();
  const hostClient = useClient();
  const childThread = useThread(childThreadTarget);
  const childCard = useHostSelector((s) => s.state.cards[childThreadTarget], Object.is);
  const computerUseState = useHostSelector((s) => s.computerUseState ?? INITIAL_COMPUTER_USE_STATE, Object.is);
  const dockThreadId = childCard?.id ?? agent.childThreadId ?? childThreadTarget;
  const cursorThreadKey = childCard ? threadKey(childCard.id, childCard.machine) : childThreadTarget;
  const desktopCursor = useDesktopAgentCursor(hostClient, cursorThreadKey);
  const [cuaError, setCuaError] = useState<string | null>(null);
  const [remoteCuaStop, setRemoteCuaStop] = useState<{
    readonly scopeKey: string;
    readonly reason: string | null;
    readonly stoppedAt: number;
  } | null>(null);
  const returningToBotRef = useRef(false);
  const isRemoteThread = childCard?.machine != null || threadKeyParts(childThreadTarget) !== null;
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
    onOpenComputerUseSettings ?? (() => { void navigate({ to: '/settings/computer-use' }); });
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
    try {
      if (dock.resumeComputerUsePause) {
        await dock.resumeComputerUsePause();
        return;
      }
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
        return;
      }
      if (effectiveCuaStop.emergencyStopped) {
        const result = await sendCuaControl('resume');
        if (result.ok) hostClient?.clearThreadAgentCursor(cursorThreadKey);
        else setCuaError(result.error?.message ?? webT('cua.returnToBot.failed', undefined, locale));
        return;
      }
      setCuaError(webT('cua.returnToBot.noActiveHandoff', undefined, locale));
    } finally {
      returningToBotRef.current = false;
    }
  };
  const submitWithDock = async () => {
    const text = (editorRef.current?.getValue() ?? draft).trim();
    const shouldSend = await dock.beforeSend(text);
    if (!shouldSend) return;
    await onSubmitMessage(text);
  };
  const dockedSendButton = (
    <button
      type="button"
      data-send=""
      aria-label={tr('agents.detail.send')}
      disabled={!canSend || dock.inputDisabled}
      onClick={() => void submitWithDock()}
      className="cursor-pointer transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:opacity-40"
      style={{
        alignItems: 'center',
        backgroundColor: canSend && !dock.inputDisabled ? 'var(--goat2-ink, #0D0D0D)' : 'var(--goat2-primary-disabled, #0D0D0D33)',
        border: 'none',
        borderRadius: 9999,
        display: 'flex',
        height: 28,
        justifyContent: 'center',
        padding: 0,
        width: 28,
        flexShrink: 0,
      }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 19V5M5 12l7-7 7 7" fill="none" stroke="var(--goat2-primary-ink, #FFFFFF)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </button>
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
  return (
    <V1ThreadComposer
      variant="thread"
      showAttach={false}
      providerUsage={null}
      statusStrip={statusStrip}
      drawer={dock.drawer}
      input={
        <V1ComposerEditor
          ref={editorRef}
          value={draft}
          placeholder={dock.placeholder ?? reason ?? tr('agents.detail.messagePlaceholder', { name })}
          ariaLabel={tr('agents.detail.messageAria', { name })}
          disabled={Boolean(reason) || dock.inputDisabled}
          isRunning={agent.lifecycle === 'running' && dock.active !== 'question'}
          enableInlineChips={false}
          onChange={dock.onInput}
          onSubmit={() => void submitWithDock()}
        />
      }
      picker={modelMeta ? <span data-agent-composer-model="" className="min-w-0 truncate text-xs text-muted-foreground">{modelMeta}</span> : null}
      voice={reason || dock.inputDisabled ? undefined : { scopeKey: `agent:${agent.key}`, disabled: sending, onTranscript: (text) => editorRef.current?.insertTextAtCursor(text) }}
      send={dock.primary ?? dockedSendButton}
    />
  );
}

export function AgentDetail({ agent, visible, loadDetail, onBack, onOpenThread, onFullView, sendMessage, onOpenComputerUseSettings, nativeMain = false, provider = null, agentCount, agentIndex, onPreviousAgent, onNextAgent }: {
  agent: AgentEntry; visible: boolean; loadDetail: LoadAgentDetail; onBack: () => void; onOpenThread: (threadId: string) => void; onFullView?: () => void; sendMessage?: (threadId: string, text: string) => Promise<void>; onOpenComputerUseSettings?: () => void; nativeMain?: boolean; provider?: ServerProviderEntry | null; agentCount?: number; agentIndex?: number; onPreviousAgent?: (() => void) | undefined; onNextAgent?: (() => void) | undefined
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
    const target = JSON.stringify([agent.key, agent.runId, agent.origin, agent.itemId, childThreadTarget, attempt])
    if (!agent.canOpenDetail || (agent.origin === 'provider_native' && !agent.itemId) || (agent.origin === 'app_owned' && !childThreadTarget)) {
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
      loadedTargetRef.current = { target, available: data.kind === 'available' }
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
    catch (error) { setSendError(error instanceof Error ? error.message : String(error)) }
    finally { sendingRef.current = false; setSending(false) }
  }
  const submit = () => submitText()
  const showStepper = (agentCount === undefined || agentCount > 1) && (onPreviousAgent !== undefined || onNextAgent !== undefined)
  const canSend = !reason && !sending && draft.trim().length > 0
  const modelMeta = [agent.model, agent.effort].filter(Boolean).join(' · ')
  // The subtitle describes the agent as GOAT 1 does (mobile SubagentRow.tsx:57-99 + SubagentMetadata :105-190, desktop
  // SubagentTooltipContent.tsx:121-186, RemoteLineageRow.tsx:58-59 @ 916b5ccc1b2): the task it was given, then what it is
  // (GOAT thread / provider subagent), its provider, model and effort, and the machine it runs on.
  const task = taskTitle(agent.task)
  const role = agent.origin === 'provider_native' ? (agent.driver === 'codex' ? tr('agents.detail.codexSubagent') : tr('agents.detail.providerSubagent')) : tr('agents.detail.goatThread')
  const providerName = provider?.displayName?.trim() || null
  const meta = [role, providerName && !role.toLowerCase().includes(providerName.toLowerCase()) ? providerName : null, agent.model, agent.effort, agent.remotePeerLabel ?? null].filter(Boolean).join(' · ')
  const composerStatusStrip = sendError
    ? <p role="alert" className="px-1 text-xs text-destructive">{sendError}</p>
    : undefined
  const sendButton = (
    <button
      type="button"
      data-send=""
      aria-label={tr('agents.detail.send')}
      disabled={!canSend}
      onClick={() => void submit()}
      className="cursor-pointer transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:opacity-40"
      style={{
        alignItems: 'center',
        backgroundColor: canSend ? 'var(--goat2-ink, #0D0D0D)' : 'var(--goat2-primary-disabled, #0D0D0D33)',
        border: 'none',
        borderRadius: 9999,
        display: 'flex',
        height: 28,
        justifyContent: 'center',
        padding: 0,
        width: 28,
        flexShrink: 0,
      }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 19V5M5 12l7-7 7 7" fill="none" stroke="var(--goat2-primary-ink, #FFFFFF)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </button>
  )
  return <section aria-label={tr('agents.detail.sectionAria')} style={{ containerType: 'inline-size' }} className="flex min-h-0 min-w-0 flex-1 flex-col bg-background">
    {!nativeMain && <header className="flex shrink-0 items-start gap-2 border-b border-border px-3 py-2.5 text-sm">
      <button
        type="button"
        aria-label={tr('agents.detail.back')}
        className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onClick={onBack}
      >
        <ArrowLeftIcon />
      </button>
      <div className="min-w-0 flex-1 pt-0.5">
        <div className="flex min-h-6 min-w-0 items-center gap-2">
          <h2 className="min-w-0 truncate text-sm font-medium leading-5 text-foreground">{name}</h2>
          <span data-agent-detail-status="" className="shrink-0"><AgentRowStatus agent={agent} /></span>
        </div>
        {task && task !== name && <p data-agent-detail-task="" className="truncate text-xs leading-4 text-foreground/80">{task}</p>}
        <p data-agent-detail-meta="" className="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs leading-4 text-muted-foreground">
          <AgentAvatar agent={{ ...agent, needsYou: false, lifecycle: 'unknown' }} provider={provider} />
          <span className="min-w-0 truncate">{meta}</span>
        </p>
      </div>
      <div className="flex shrink-0 items-center gap-1 pt-0.5">
        {showStepper && (
          // GOAT 1's find-bar pager (ThreadFindBar.tsx:105-140 @ 916b5ccc1b2): position first, then Previous and Next.
          <div className="flex items-center gap-0.5" role="group" aria-label={tr('agents.detail.navAria')}>
            {agentIndex !== undefined && agentCount !== undefined && (
              <>
                <span aria-live="polite" className="sr-only">{tr('agents.detail.position', { index: agentIndex + 1, count: agentCount })}</span>
                <span aria-hidden="true" className="min-w-10 text-center text-xs tabular-nums text-muted-foreground" data-agent-stepper-position="">{agentIndex + 1}/{agentCount}</span>
              </>
            )}
            <button
              type="button"
              aria-label={tr('agents.detail.previous')}
              disabled={!onPreviousAgent}
              onClick={() => onPreviousAgent?.()}
              className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
            >
              <ChevronLeftIcon />
            </button>
            <button
              type="button"
              aria-label={tr('agents.detail.next')}
              disabled={!onNextAgent}
              onClick={() => onNextAgent?.()}
              className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
            >
              <ChevronRightIcon />
            </button>
          </div>
        )}
        {showStepper && onFullView && <span aria-hidden="true" className="mx-1 h-4 w-px bg-border" />}
        {onFullView && (
          <button
            type="button"
            aria-label={tr('agents.detail.fullView')}
            className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            onClick={onFullView}
          >
            <ExternalLinkIcon />
          </button>
        )}
      </div>
    </header>}
    {state.kind === 'loading' && (
      <div
        role="status"
        aria-label={tr('agents.detail.loadingAria')}
        data-agent-detail-skeleton=""
        className="flex-1 space-y-3 p-4 text-sm"
      >
        <span className="sr-only">{tr('agents.detail.loadingSr')}</span>
        <div className="space-y-1.5">
          <span aria-hidden="true" className="block h-3.5 w-1/4 animate-pulse rounded bg-muted" />
          <span aria-hidden="true" className="block h-3 w-full animate-pulse rounded bg-muted" />
          <span aria-hidden="true" className="block h-3 w-5/6 animate-pulse rounded bg-muted" />
        </div>
        <div className="space-y-1.5 pt-1">
          <span aria-hidden="true" className="block h-3.5 w-1/3 animate-pulse rounded bg-muted" />
          <span aria-hidden="true" className="block h-3 w-11/12 animate-pulse rounded bg-muted" />
          <span aria-hidden="true" className="block h-3 w-2/3 animate-pulse rounded bg-muted" />
        </div>
      </div>
    )}
    {state.kind === 'unavailable' && <div className="flex-1 overflow-y-auto p-4 text-sm text-muted-foreground"><p>{state.reason}</p><dl className="mt-3 space-y-3"><div><dt className="font-medium text-foreground">{tr('agents.detail.delegatedTask')}</dt><dd className="whitespace-pre-wrap">{agent.task || tr('agents.detail.noTaskRecorded')}</dd></div>{agent.summary && <div><dt className="font-medium text-foreground">{tr('agents.detail.lastUpdate')}</dt><dd className="whitespace-pre-wrap">{agent.summary}</dd></div>}</dl></div>}
    {state.kind === 'error' && <p className="flex-1 p-4 text-sm" role="alert">{tr('agents.detail.loadError', { message: state.message })} <button type="button" className="rounded underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" onClick={() => setAttempt(n => n + 1)}>{tr('agents.detail.retry')}</button></p>}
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
              ref={editorRef}
              value={draft}
              placeholder={reason ?? tr('agents.detail.messagePlaceholder', { name })}
              ariaLabel={tr('agents.detail.messageAria', { name })}
              disabled={Boolean(reason)}
              isRunning={agent.lifecycle === 'running'}
              enableInlineChips={false}
              onChange={setDraft}
              onSubmit={() => void submit()}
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
      <V1ProviderSubagentRow provider={provider} showInstanceBadge={false} modelLabel={agent.model ?? tr('agents.detail.modelNotReported')} effortLabel={agent.effort} status={{ status: agent.lifecycle === 'done' ? 'completed' : agent.lifecycle === 'queued' ? 'pending' : agent.lifecycle === 'unknown' ? 'idle' : agent.lifecycle, startedAt: agent.createdAt === null ? null : new Date(agent.createdAt).toISOString(), completedAt: agent.lifecycle === 'running' || agent.updatedAt === null ? null : new Date(agent.updatedAt).toISOString() }} onOpenParent={nativeMain ? onBack : null} />
    </div>}
  </section>
}
