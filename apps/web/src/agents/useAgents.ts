import { useRef, useSyncExternalStore } from 'react'
import type { HostClient } from '../host/client.ts'
import { getAgentProjectionStore } from './projectionStore.ts'
import { findAgentEntry } from './workflowAgents.ts'
import type { AgentEntry, AgentProjection } from './model.ts'

const empty: AgentProjection = { entries: [], counts: { total: 0, running: 0, needsYou: 0, failed: 0, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 0 }
const subscribeEmpty = () => () => {}
const getEmpty = () => empty
export function useAgents(client: HostClient | null, threadId: string | null) {
  const store = client === null || threadId === null ? null : getAgentProjectionStore(client, threadId)
  return useSyncExternalStore(store?.subscribe ?? subscribeEmpty, store?.getSnapshot ?? getEmpty, store?.getSnapshot ?? getEmpty)
}

// The thread header needs a count and its current native selection, not every worker update.
export function usePanelAgents(client: HostClient, threadId: string | null, nativeKey: string | null) {
  const store = threadId === null ? null : getAgentProjectionStore(client, threadId)
  const last = useRef<{ total: number; complete: boolean; nativeAgent: AgentEntry | undefined } | null>(null)
  const read = () => {
    const projection = store?.getSnapshot() ?? empty
    const total = projection.counts.total
    const complete = nativeKey === null || !projection.nativeHistoryPending
    const selected = nativeKey === null ? undefined : findAgentEntry(projection.entries, nativeKey)
    const nativeAgent = selected?.origin === 'provider_native' ? selected : undefined
    if (last.current?.total === total && last.current.complete === complete && last.current.nativeAgent === nativeAgent) return last.current
    last.current = { total, complete, nativeAgent }
    return last.current
  }
  return useSyncExternalStore(store?.subscribe ?? subscribeEmpty, read, read)
}
