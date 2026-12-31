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
