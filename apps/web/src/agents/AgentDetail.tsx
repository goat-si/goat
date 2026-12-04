import { agentName as agentTitleName } from './agentTitle'
import { useEffect, useRef, useState } from 'react'
import type { AgentEntry } from './model'
import type { LogLine, TurnItem, ContentStreamKind } from '../host/wire'
import { useWebT, type WebTranslationKey, type WebTranslationVars } from '../i18n/index.ts'
import { AgentTranscript } from './AgentTranscript'
import {
  V1ComposerEditor,
  V1ProviderSubagentRow,
  V1ThreadComposer,
  type V1ComposerEditorHandle,
} from '@v1/surfaces'
import type { ServerProviderEntry, SubagentActivity } from '@goat2/contracts-rs'

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string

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
function statusText(agent: AgentEntry, now: number, tr: WebTranslate): string {
  if (agent.needsYou) return tr('agents.status.needsYou')
  if (agent.lifecycle === 'running') {
    return agent.createdAt === null
      ? tr('agents.status.working')
      : tr('agents.status.elapsedSeconds', { seconds: Math.max(0, Math.floor((now - agent.createdAt) / 1000)) })
  }
  if (agent.lifecycle === 'done') {
    if (agent.updatedAt === null) return tr('agents.status.finished')
    const minutes = Math.max(0, Math.floor((now - agent.updatedAt) / 60000))
    if (minutes < 1) return tr('agents.status.justNow')
    if (minutes < 60) return tr('agents.status.minutesAgo', { count: minutes })
    if (minutes < 1440) return tr('agents.status.hoursAgo', { count: Math.floor(minutes / 60) })
    return tr('agents.status.daysAgo', { count: Math.floor(minutes / 1440) })
  }
  if (agent.lifecycle === 'failed') return tr('agents.status.failed')
  if (agent.lifecycle === 'interrupted') return tr('agents.status.stopped')
  return agent.lifecycle === 'queued' ? tr('agents.status.queued') : tr('agents.status.unavailable')
}

export function AgentDetail({ agent, visible, loadDetail, onBack, onOpenThread, onFullView, sendMessage, nativeMain = false, provider = null, agentCount, agentIndex, onPreviousAgent, onNextAgent }: {
  agent: AgentEntry; visible: boolean; loadDetail: LoadAgentDetail; onBack: () => void; onOpenThread: (threadId: string) => void; onFullView?: () => void; sendMessage?: (threadId: string, text: string) => Promise<void>; nativeMain?: boolean; provider?: ServerProviderEntry | null; agentCount?: number; agentIndex?: number; onPreviousAgent?: (() => void) | undefined; onNextAgent?: (() => void) | undefined
}) {
  const tr = useWebT()
  const [state, setState] = useState<{ kind: 'loading' } | { kind: 'error'; message: string } | AgentDetailData>({ kind: 'loading' })
  const [now, setNow] = useState(Date.now())
  useEffect(() => { if (agent.lifecycle !== 'running') return; const timer = setInterval(() => setNow(Date.now()), 1000); return () => clearInterval(timer) }, [agent.lifecycle])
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
  const submit = async () => {
    const text = (editorRef.current?.getValue() ?? draft).trim()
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
  const showStepper = (agentCount === undefined || agentCount > 1) && (onPreviousAgent !== undefined || onNextAgent !== undefined)
  const canSend = !reason && !sending && draft.trim().length > 0
  const modelMeta = [agent.model, agent.effort].filter(Boolean).join(' · ')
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
    {!nativeMain && <header className="flex shrink-0 items-center gap-2 border-b border-border px-3 py-2 text-sm">
      <button
        type="button"
        aria-label={tr('agents.detail.back')}
        className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onClick={onBack}
      >
        <ArrowLeftIcon />
      </button>
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-2">
          <h2 className="min-w-0 truncate text-sm font-medium text-foreground">{name}</h2>
          <span className={`shrink-0 text-xs tabular-nums ${agent.lifecycle === 'failed' && !agent.needsYou ? 'text-destructive' : 'text-muted-foreground'}`}>{agent.needsYou && <span aria-hidden="true" className="mr-1 inline-block h-1.5 w-1.5 rounded-full" style={{ backgroundColor: 'var(--goat2-accent-blue, #0169CC)' }} />}{statusText(agent, now, tr)}</span>
        </div>
        <p className="truncate text-xs text-muted-foreground">{agent.origin === 'provider_native' ? (agent.driver === 'codex' ? tr('agents.detail.codexSubagent') : tr('agents.detail.providerSubagent')) : tr('agents.detail.goatThread')}{taskTitle(agent.task) ? ` · ${taskTitle(agent.task)}` : ''}</p>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {showStepper && (
          <div className="flex items-center gap-0.5" role="group" aria-label={tr('agents.detail.navAria')}>
            <button
              type="button"
              aria-label={tr('agents.detail.previous')}
              disabled={!onPreviousAgent}
              onClick={() => onPreviousAgent?.()}
              className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
            >
              <ChevronLeftIcon />
            </button>
            {agentIndex !== undefined && agentCount !== undefined && (
              <span className="min-w-8 text-center text-xs tabular-nums text-muted-foreground" data-agent-stepper-position="">
                {agentIndex + 1} / {agentCount}
              </span>
            )}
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
    {state.kind === 'available' && <AgentTranscript agent={agent} data={state} onOpenThread={onOpenThread} />}
    {!nativeMain && (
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
    )}
    {nativeMain && <div className="border-t border-border px-4 pb-3" style={{ containerType: 'inline-size', containerName: 'composer-surface' }}>
      <p className="px-5 pt-2 text-xs text-muted-foreground">{reason}</p>
      <V1ProviderSubagentRow provider={provider} showInstanceBadge={false} modelLabel={agent.model ?? tr('agents.detail.modelNotReported')} effortLabel={agent.effort} status={{ status: agent.lifecycle === 'done' ? 'completed' : agent.lifecycle === 'queued' ? 'pending' : agent.lifecycle === 'unknown' ? 'idle' : agent.lifecycle, startedAt: agent.createdAt === null ? null : new Date(agent.createdAt).toISOString(), completedAt: agent.lifecycle === 'running' || agent.updatedAt === null ? null : new Date(agent.updatedAt).toISOString() }} onOpenParent={onBack} />
    </div>}
  </section>
}
