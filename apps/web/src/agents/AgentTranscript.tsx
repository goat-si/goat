import { useMemo } from 'react'
import { V1ThreadTimeline } from '@v1/surfaces'
import type { LogLine, TurnItem } from '../host/wire'
import type { AgentEntry } from './model'
import type { AgentDetailData } from './AgentDetail'

// Native engine subagents do not have a GOAT log. Project their recorded prompt and response through the same
// timeline seam as a real thread; keep progress visible while the engine is still working.
export function nativeLines(agent: AgentEntry, data: Extract<AgentDetailData, { kind: 'available' }>): LogLine[] {
  const at = new Date(agent.createdAt ?? 0).toISOString()
  const threadId = agent.parentThreadId
  const runId = `native:${agent.key}`
  const make = (seq: number, event: object) => ({ v: 1, seq, at, ...event }) as LogLine
  const lines: LogLine[] = [
    make(1, { type: 'input.accepted', inputId: 'prompt', from: { kind: 'user' }, mode: 'followup', text: data.task || agent.task || '', clientRequestId: 'prompt' }),
    make(2, { type: 'run.started', runId, inputIds: ['prompt'], generation: 1, engineRef: null }),
  ]
  if (data.finalResponse) {
    const item = { id: 'result', threadId, runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 0, status: 'completed', title: null, startedAt: at, completedAt: at, updatedAt: at, type: 'assistant_message', messageId: 'result', text: data.finalResponse, streaming: false } as TurnItem
    lines.push(make(3, { type: 'item.completed', runId, engineLocator: null, item }))
  }
  if (agent.lifecycle !== 'running' && agent.lifecycle !== 'queued') lines.push(make(4, { type: 'run.finished', runId, outcome: 'completed' }))
  return lines
}

export function AgentTranscript({ agent, data, onOpenThread }: { agent: AgentEntry; data: Extract<AgentDetailData, { kind: 'available' }>; onOpenThread: (threadId: string) => void }) {
  const native = useMemo(() => nativeLines(agent, data), [agent, data])
  const thread = data.thread
  return <div className="relative flex min-h-0 flex-1 flex-col">
    <V1ThreadTimeline threadId={agent.childThreadId ?? agent.parentThreadId} lines={thread?.lines ?? native} streaming={thread?.streaming ?? {}} {...(thread ? { running: thread.running, streamKinds: thread.streamKinds } : {})} onOpenThread={onOpenThread} />
    {!thread && data.activity && <p className="px-4 py-2 text-sm text-muted-foreground whitespace-pre-wrap">{data.activity}</p>}
  </div>
}
