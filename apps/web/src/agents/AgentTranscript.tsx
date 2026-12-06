import { useMemo } from 'react'
import { V1Boundary, V1ThreadTimeline } from '@v1/surfaces'
import { webT } from '../i18n/index.ts'
import type { LogLine, TurnItem } from '../host/wire'
import type { AgentEntry } from './model'
import type { AgentDetailData } from './AgentDetail'

// Native engine subagents do not have a GOAT log. Project their recorded prompt, reply-only subagentActivity
// steps (from get_turn_item), and final response through the same timeline seam as a real thread; keep
// progress visible while the engine is still working.
export function nativeLines(agent: AgentEntry, data: Extract<AgentDetailData, { kind: 'available' }>): LogLine[] {
  const at = new Date(agent.createdAt ?? 0).toISOString()
  const threadId = agent.parentThreadId
  const runId = `native:${agent.key}`
  const promptText = data.task || agent.task || ''
  let seq = 1
  let ordinal = 0
  const make = (eventAt: string, event: object) => ({ v: 1, seq: seq++, at: eventAt, ...event }) as LogLine
  const pushItem = (lines: LogLine[], eventAt: string, id: string, status: string, title: string | null, body: object) => {
    const item = {
      id,
      threadId,
      runId,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: ordinal++,
      status,
      title,
      startedAt: eventAt,
      completedAt: eventAt,
      updatedAt: eventAt,
      ...body,
    } as TurnItem
    lines.push(make(eventAt, { type: 'item.completed', runId, engineLocator: null, item }))
  }

  const lines: LogLine[] = [
    make(at, { type: 'input.accepted', inputId: 'prompt', from: { kind: 'user' }, mode: 'followup', text: promptText, clientRequestId: 'prompt' }),
    make(at, { type: 'run.started', runId, inputIds: ['prompt'], generation: 1, engineRef: null }),
  ]

  const activity = data.subagentActivity
  if (activity?.truncated) {
    pushItem(lines, at, 'activity-truncated', 'completed', null, {
      type: 'system_notice',
      message: webT('agents.transcript.truncated'),
      severity: 'info',
    })
  }

  const finalTrimmed = data.finalResponse?.trim() ?? ''
  const promptTrimmed = promptText.trim()
  const steps = activity?.steps ?? []
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i]
    if (!step) continue
    const stepAt = step.at ?? at
    const text = step.text?.trim() ?? ''
    const tools = step.tools?.filter((name) => name.trim().length > 0) ?? []

    if (step.kind === 'input') {
      if (i === 0 && promptTrimmed.length > 0 && text === promptTrimmed) continue
      if (!text) continue
      pushItem(lines, stepAt, `step-input-${i}`, 'completed', null, {
        type: 'user_message',
        createdBy: 'user',
        creationSource: 'web',
        messageId: `step-input-${i}`,
        inputIntent: 'followup',
        text: step.text ?? text,
        attachments: [],
      })
      continue
    }

    if (step.kind === 'model') {
      for (let t = 0; t < tools.length; t++) {
        const toolName = tools[t] ?? 'Tool'
        pushItem(lines, stepAt, `step-model-tool-${i}-${t}`, step.error ? 'failed' : 'completed', toolName, {
          type: 'dynamic_tool',
          toolName,
          input: {},
        })
      }
      if (text && !(finalTrimmed.length > 0 && i === steps.length - 1 && text === finalTrimmed)) {
        pushItem(lines, stepAt, `step-model-${i}`, step.error ? 'failed' : 'completed', step.model ?? null, {
          type: 'assistant_message',
          messageId: `step-model-${i}`,
          text: step.text ?? text,
          streaming: false,
        })
      }
      continue
    }

    if (step.kind === 'tool_output') {
      const toolLabel = tools.length > 0 ? tools.join(', ') : step.error ? webT('agents.transcript.toolFailed') : webT('agents.transcript.toolOutput')
      pushItem(lines, stepAt, `step-tool-${i}`, step.error ? 'failed' : 'completed', toolLabel, {
        type: 'dynamic_tool',
        toolName: tools[0] ?? toolLabel,
        input: {},
        ...(step.text !== undefined ? { output: step.text } : {}),
        ...(text ? { toolSummary: text.split(/\r?\n/)[0]?.slice(0, 120) } : {}),
      })
      continue
    }

    const fallbackText = text || tools.join(', ')
    if (fallbackText) {
      pushItem(lines, stepAt, `step-other-${i}`, step.error ? 'failed' : 'completed', null, {
        type: 'system_notice',
        message: fallbackText,
        severity: step.error ? 'warning' : 'info',
      })
    }
  }

  if (data.finalResponse) {
    pushItem(lines, at, 'result', 'completed', null, {
      type: 'assistant_message',
      messageId: 'result',
      text: data.finalResponse,
      streaming: false,
    })
  }
  if (agent.lifecycle !== 'running' && agent.lifecycle !== 'queued') {
    lines.push(make(at, { type: 'run.finished', runId, outcome: agent.lifecycle === 'failed' ? 'failed' : 'completed' }))
  }
  return lines
}

export function AgentTranscript({ agent, data, onOpenThread, scrollToEndDock = null }: { agent: AgentEntry; data: Extract<AgentDetailData, { kind: 'available' }>; onOpenThread: (threadId: string) => void; scrollToEndDock?: HTMLElement | null }) {
  const native = useMemo(() => nativeLines(agent, data), [agent, data])
  const thread = data.thread
  const timelineThreadId = agent.viewThreadId ?? agent.childThreadId ?? agent.parentThreadId
  return (
    <V1Boundary data-timeline={timelineThreadId} style={{ display: 'flex', flex: 1, flexDirection: 'column', minHeight: 0, minWidth: 0 }}>
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        <V1ThreadTimeline
          threadId={timelineThreadId}
          lines={thread?.lines ?? native}
          streaming={thread?.streaming ?? {}}
          {...(thread ? { running: thread.running, streamKinds: thread.streamKinds, ...(thread.cwd ? { cwd: thread.cwd } : {}), ...(thread.stopped !== undefined ? { stopped: thread.stopped } : {}) } : {})}
          onOpenThread={onOpenThread}
          scrollToEndDock={scrollToEndDock}
        />
        {!thread && data.activity && <p className="px-4 py-2 text-sm text-muted-foreground whitespace-pre-wrap">{data.activity}</p>}
      </div>
    </V1Boundary>
  )
}
