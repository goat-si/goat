import { agentName as agentTitleName } from './agentTitle'
import { useEffect, useRef, useState } from 'react'
import type { AgentEntry } from './model'
import type { LogLine, TurnItem, ContentStreamKind } from '../host/wire'
import { useWebT, type WebTranslationKey, type WebTranslationVars } from '../i18n/index.ts'
import { isImeComposingEvent } from '../ui-state/ime'
import { AgentTranscript } from './AgentTranscript'
import { V1ProviderSubagentRow } from '@v1/surfaces'
import type { ServerProviderEntry, SubagentActivity } from '@goat2/contracts-rs'

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string

function ArrowLeftIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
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

export type AgentDetailData =
  /** task: the full recorded delegated task when the read returns it; the projected task can be bounded (native
   * summaries keep at most 200 UTF-16 units). subagentActivity: reply-only native transcript steps from get_turn_item. */
  | { kind: 'available'; activity: string | null; finalResponse: string | null; task?: string | null; subagentActivity?: SubagentActivity | null; thread?: { lines: readonly LogLine[]; streaming: Readonly<Record<string, string>>; running: Readonly<Record<string, TurnItem>>; streamKinds: Readonly<Record<string, ContentStreamKind>> } }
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
  const [sendError, setSendError] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const loadedTargetRef = useRef<{ target: string; available: boolean }>({ target: '', available: false })
  useEffect(() => {
    if (!visible) return
    const target = JSON.stringify([agent.key, agent.runId, agent.origin, agent.itemId, agent.childThreadId, attempt])
    if (!agent.canOpenDetail || (agent.origin === 'provider_native' && !agent.itemId) || (agent.origin === 'app_owned' && !agent.childThreadId)) {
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
  }, [agent.key, agent.runId, agent.origin, agent.itemId, agent.childThreadId, agent.canOpenDetail, agent.origin === 'provider_native' ? agent.updatedAt : null, agent.origin === 'provider_native' ? agent.lifecycle : null, visible, loadDetail, attempt])
  const name = agentName(agent)
  const reason = agent.origin === 'provider_native'
    ? (agent.lifecycle === 'done' ? tr('agents.detail.subagentFinished') : tr('agents.detail.cannotMessageYet'))
    : !agent.childThreadId || !sendMessage ? tr('agents.detail.messagingUnavailable') : null
  const submit = async () => {
    const text = draft.trim()
    if (!text || reason || !agent.childThreadId || !sendMessage || sendingRef.current) return
    sendingRef.current = true
    setSending(true)
    setSendError(null)
    try { await sendMessage(agent.childThreadId, text); setDraft(current => current.trim() === text ? '' : current) }
    catch (error) { setSendError(error instanceof Error ? error.message : String(error)) }
    finally { sendingRef.current = false; setSending(false) }
  }
  const showStepper = (agentCount === undefined || agentCount > 1) && (onPreviousAgent !== undefined || onNextAgent !== undefined)
  return <section aria-label={tr('agents.detail.sectionAria')} className="flex min-h-0 min-w-0 flex-1 flex-col text-sm">
    {!nativeMain && <header className="border-b border-border p-3 space-y-2">
      <div className="flex items-center justify-between gap-2">
        <button
          type="button"
          className="inline-flex items-center gap-1 rounded text-muted-foreground hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          onClick={onBack}
        >
          <ArrowLeftIcon />
          <span>{agentCount === undefined ? tr('agents.detail.back') : tr('agents.detail.allAgents', { count: agentCount })}</span>
        </button>
        <div className="flex items-center gap-2">
          {showStepper && (
            <div className="flex items-center gap-1" role="group" aria-label={tr('agents.detail.navAria')}>
              <button
                type="button"
                aria-label={tr('agents.detail.previous')}
                disabled={!onPreviousAgent}
                onClick={() => onPreviousAgent?.()}
                className="inline-flex h-6 w-6 items-center justify-center rounded border border-border text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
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
                className="inline-flex h-6 w-6 items-center justify-center rounded border border-border text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40"
              >
                <ChevronRightIcon />
              </button>
            </div>
          )}
          {onFullView && (
            <button
              type="button"
              className="rounded text-muted-foreground hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={onFullView}
            >
              {tr('agents.detail.fullView')}
            </button>
          )}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2"><h2 className="break-words font-semibold text-foreground">{name}</h2><span className={`text-xs tabular-nums ${agent.lifecycle === 'failed' && !agent.needsYou ? 'text-destructive' : 'text-muted-foreground'}`}>{agent.needsYou && <span aria-hidden="true" className="mr-1 inline-block h-1.5 w-1.5 rounded-full" style={{ backgroundColor: 'var(--goat2-accent-blue, #0169CC)' }} />}{statusText(agent, now, tr)}</span></div>
      <p className="text-xs text-muted-foreground" title={[agent.model, agent.effort].filter(Boolean).join(' · ')}>{agent.origin === 'provider_native' ? (agent.driver === 'codex' ? tr('agents.detail.codexSubagent') : tr('agents.detail.providerSubagent')) : tr('agents.detail.goatThread')}{taskTitle(agent.task) ? ` · ${taskTitle(agent.task)}` : ''}</p>
    </header>}
    {state.kind === 'loading' && (
      <div
        role="status"
        aria-label={tr('agents.detail.loadingAria')}
        data-agent-detail-skeleton=""
        className="space-y-3 p-4"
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
    {state.kind === 'unavailable' && <div className="p-4 text-muted-foreground"><p>{state.reason}</p><dl className="mt-3 space-y-3"><div><dt className="font-medium text-foreground">{tr('agents.detail.delegatedTask')}</dt><dd className="whitespace-pre-wrap">{agent.task || tr('agents.detail.noTaskRecorded')}</dd></div>{agent.summary && <div><dt className="font-medium text-foreground">{tr('agents.detail.lastUpdate')}</dt><dd className="whitespace-pre-wrap">{agent.summary}</dd></div>}</dl></div>}
    {state.kind === 'error' && <p className="p-4" role="alert">{tr('agents.detail.loadError', { message: state.message })} <button type="button" className="rounded underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" onClick={() => setAttempt(n => n + 1)}>{tr('agents.detail.retry')}</button></p>}
    {state.kind === 'available' && <AgentTranscript agent={agent} data={state} onOpenThread={onOpenThread} />}
    {!nativeMain && <form className="border-t border-border p-3" onSubmit={event => { event.preventDefault(); void submit() }}>
      <div className="flex gap-2 rounded-xl border border-border bg-background p-2 focus-within:border-foreground/40 focus-within:ring-2 focus-within:ring-ring"><textarea aria-label={tr('agents.detail.messageAria', { name })} placeholder={tr('agents.detail.messagePlaceholder', { name })} className="min-h-10 min-w-0 flex-1 resize-y bg-transparent p-1 focus-visible:outline-none" disabled={!!reason} value={draft} onChange={event => setDraft(event.target.value)} onKeyDown={event => { if (event.repeat || event.key !== 'Enter' || event.shiftKey || event.altKey || event.ctrlKey || event.metaKey || isImeComposingEvent(event)) return; event.preventDefault(); void submit() }} /><button className="rounded-lg bg-foreground px-3 py-1 text-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40" type="submit" disabled={!!reason || sending || !draft.trim()}>{tr('agents.detail.send')}</button></div>
      {reason && <p className="mt-1 text-xs text-muted-foreground">{reason}</p>}{sendError && <p role="alert" className="mt-1">{sendError}</p>}
    </form>}
    {nativeMain && <div className="border-t border-border px-4 pb-3" style={{ containerType: 'inline-size', containerName: 'composer-surface' }}>
      <p className="px-5 pt-2 text-xs text-muted-foreground">{reason}</p>
      <V1ProviderSubagentRow provider={provider} showInstanceBadge={false} modelLabel={agent.model ?? tr('agents.detail.modelNotReported')} effortLabel={agent.effort} status={{ status: agent.lifecycle === 'done' ? 'completed' : agent.lifecycle === 'queued' ? 'pending' : agent.lifecycle === 'unknown' ? 'idle' : agent.lifecycle, startedAt: agent.createdAt === null ? null : new Date(agent.createdAt).toISOString(), completedAt: agent.lifecycle === 'running' || agent.updatedAt === null ? null : new Date(agent.updatedAt).toISOString() }} onOpenParent={onBack} />
    </div>}
  </section>
}
