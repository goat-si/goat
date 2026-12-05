import { useRef, useSyncExternalStore } from 'react'
import type { HostClient } from '../host/client.ts'
import { getAgentProjectionStore } from './projectionStore.ts'
import type { AgentProjection } from './model.ts'

const empty: AgentProjection = { entries: [], counts: { total: 0, running: 0, needsYou: 0, failed: 0, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 0 }
const subscribeEmpty = () => () => {}
const getEmpty = () => empty
export function useAgents(client: HostClient | null, threadId: string | null) {
  const store = client === null || threadId === null ? null : getAgentProjectionStore(client, threadId)
  return useSyncExternalStore(store?.subscribe ?? subscribeEmpty, store?.getSnapshot ?? getEmpty, store?.getSnapshot ?? getEmpty)
}

/**
 * Part 3 #4: what a component reads from a thread's agents projection, re-rendering only when that part changes (an equal
 * result keeps the previous value). The projection publishes at most once a second while children run; a screen that
 * shows only the agent count need not re-render with every publish.
 */
export function useAgentsSelect<T>(client: HostClient | null, threadId: string | null, select: (projection: AgentProjection) => T, equal: (a: T, b: T) => boolean = Object.is): T {
  const store = client === null || threadId === null ? null : getAgentProjectionStore(client, threadId)
  const last = useRef<{ value: T } | null>(null)
  const read = () => {
    const value = select(store?.getSnapshot() ?? empty)
    if (last.current && equal(last.current.value, value)) return last.current.value
    last.current = { value }
    return value
  }
  return useSyncExternalStore(store?.subscribe ?? subscribeEmpty, read, read)
}
