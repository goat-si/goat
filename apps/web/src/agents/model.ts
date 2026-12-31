import type { WorkflowRunSnapshot } from '@goat2/contracts-rs'

export type AgentOrigin = 'app_owned' | 'provider_native'
export type AgentLifecycle = 'queued' | 'running' | 'done' | 'failed' | 'interrupted' | 'unknown'

export interface AgentEntry {
  key: string
  origin: AgentOrigin
  parentThreadId: string
  childThreadId: string | null
  /** Scoped identity for reading; childThreadId remains the command target. */
  viewThreadId?: string
  parentItemId?: string | null
  parentTaskId?: string
  itemId: string | null
  itemAliases?: readonly string[]
  runId: string | null
  driver: string | null
  subagentId: string | null
  title: string | null
  task: string | null
  providerInstanceId: string | null
  model: string | null
  effort: string | null
  lifecycle: AgentLifecycle
  needsYou: boolean
  createdAt: number | null
  updatedAt: number | null
  summary: string | null
  canOpen: boolean
  canStop: boolean
  canOpenDetail: boolean
  remotePeerLabel?: string | null
  /** The task is a workflow; its agents are entries of their own. */
  isWorkflow?: true
  /** Set on an agent of a workflow: the key of that workflow's entry. The facts below come from its snapshot. */
  workflowKey?: string
  durationMs?: number | null
  tokens?: number | null
  toolCalls?: number | null
  lastToolName?: string | null
  lastToolSummary?: string | null
  /** Why it failed, in one line. */
  error?: string | null
}

export interface NativeAgentRecord {
  epoch: string
  nativeKey: string
  parentItemId?: string | null
  parentTaskId?: string
  itemId: string
  firstItemId?: string | undefined
  itemAliases?: readonly string[]
  workflow?: WorkflowRunSnapshot | undefined
  runId?: string | null
  ordinal?: number | null
  driver: string
  subagentId: string
  childThreadId: string | null
  status: string
  title: string | null
  task: string | null
  provider: string | null
  model: string | null
  summary?: string | null
  firstSeq: number
  lastSeq: number
  firstAt: number
  lastAt: number
}

export const nativeRunKey = (driver: string | null, runId: string | null | undefined, id: string) =>
  JSON.stringify([driver, runId, id])

/** First item is thread-wide for request matching. Graph edges only use items of the selected run. */
export class NativeItemAliases {
  private readonly ids = new Map<string, Set<string>>()

  add(record: NativeAgentRecord) {
    const key = nativeRunKey(record.driver, record.runId, record.subagentId)
    const ids = this.ids.get(key) ?? new Set<string>()
    if (record.itemId) ids.add(record.itemId)
    if (record.itemAliases) for (const id of record.itemAliases) ids.add(id)
    else if (record.firstItemId) ids.add(record.firstItemId)
    this.ids.set(key, ids)
  }

  of(record: NativeAgentRecord) {
    const ids = this.ids.get(nativeRunKey(record.driver, record.runId, record.subagentId))
    return ids ? [...ids].filter(id => id !== record.itemId) : []
  }
}

export interface RecoveredNativeSnapshot {
  epoch: string
  entries: ReadonlyMap<string, NativeAgentRecord>
  complete: boolean
  truncatedCount: number
}

export interface AgentProjection {
  entries: readonly AgentEntry[]
  counts: { total: number; running: number; needsYou: number; failed: number; done: number }
  loading: boolean
  stale: boolean
  complete: boolean
  nativeAgentsTruncated: boolean
  nativeAgentsDropped: number
  sourceRevision: number
}
