import { useEffect, useState } from 'react'
import type { AgentEntry } from './model'

export type AgentDetailData =
  /** task: the full recorded delegated task when the read returns it; the projected task can be bounded (native
   * summaries keep at most 200 UTF-16 units). */
  | { kind: 'available'; activity: string | null; finalResponse: string | null; task?: string | null }
  | { kind: 'unavailable'; reason: string }
export type LoadAgentDetail = (agent: AgentEntry, signal: AbortSignal, onUpdate?: (data: AgentDetailData) => void) => Promise<AgentDetailData>

export function AgentDetail({ agent, visible, loadDetail, onBack, onOpenThread }: {
  agent: AgentEntry; visible: boolean; loadDetail: LoadAgentDetail; onBack: () => void; onOpenThread: (threadId: string) => void
}) {
  const [state, setState] = useState<{ kind: 'loading' } | { kind: 'error'; message: string } | AgentDetailData>({ kind: 'loading' })
  const [attempt, setAttempt] = useState(0)
  useEffect(() => {
    if (!visible) return
    if (!agent.canOpenDetail || (agent.origin === 'provider_native' && !agent.itemId) || (agent.origin === 'app_owned' && !agent.childThreadId)) {
      setState({ kind: 'unavailable', reason: agent.origin === 'provider_native' ? 'Native activity is unavailable for this agent' : 'Activity is unavailable for this agent' })
      return
    }
    const controller = new AbortController()
    let updated = false
    setState({ kind: 'loading' })
    Promise.resolve().then(() => loadDetail(agent, controller.signal, data => { if (!controller.signal.aborted) { updated = true; setState(data) } })).then(
      data => { if (!controller.signal.aborted && !updated) setState(data) },
      error => { if (!controller.signal.aborted) setState({ kind: 'error', message: error instanceof Error ? error.message : String(error) }) },
    )
    return () => controller.abort()
  }, [agent.key, agent.runId, agent.origin, agent.itemId, agent.childThreadId, agent.canOpenDetail, visible, loadDetail, attempt])
  return <section aria-label="Agent detail" className="min-w-0 flex-1 overflow-auto p-4 text-sm">
    <div className="flex items-center justify-between gap-3"><button type="button" onClick={onBack}>← Back</button>
      {agent.canOpen && agent.childThreadId && <button type="button" onClick={() => onOpenThread(agent.childThreadId!)}>Open thread</button>}</div>
    <h2 className="mt-4 break-words font-medium text-foreground">{agent.title || agent.model || 'Agent'}</h2>
    <dl className="mt-4 space-y-4">
      <div><dt className="font-medium">Status</dt><dd className="text-muted-foreground">{agent.needsYou ? 'Needs you' : agent.lifecycle}</dd></div>
      <div><dt className="font-medium">Source</dt><dd className="text-muted-foreground">{agent.origin === 'provider_native' ? `Provider subagent (${agent.driver ?? 'unknown'})` : 'GOAT thread'}</dd></div>
      <div><dt className="font-medium">Delegated task</dt><dd className="whitespace-pre-wrap break-words text-muted-foreground">{(state.kind === 'available' && state.task) || agent.task || 'No task recorded'}</dd></div>
      <div><dt className="font-medium">Activity</dt><dd className="whitespace-pre-wrap break-words text-muted-foreground">
        {state.kind === 'loading' && 'Loading activity…'}
        {state.kind === 'unavailable' && state.reason}
        {state.kind === 'error' && <span role="alert">Could not load activity: {state.message} <button type="button" onClick={() => setAttempt(n => n + 1)}>Retry</button></span>}
        {state.kind === 'available' && (state.activity || 'No activity recorded')}
      </dd></div>
      <div><dt className="font-medium">{agent.origin === 'app_owned' && !agent.runId ? 'Latest recorded response' : 'Final response'}</dt><dd className="whitespace-pre-wrap break-words text-muted-foreground">{state.kind === 'available' ? state.finalResponse || 'No final response recorded' : 'Unavailable'}</dd></div>
    </dl>
  </section>
}
