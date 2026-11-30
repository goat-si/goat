import { useSyncExternalStore } from 'react'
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
