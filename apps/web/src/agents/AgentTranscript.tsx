import { isKnownTurnItem } from '@goat2/contracts-rs'
import { V1Boundary, V1ThreadTimeline } from '../surfaces.ts'
import { humanizeToolName, stripAgentOutputBoilerplate } from '../bot-home/workerStepPresentation.ts'
import { useWebLocale, webT, type WebLocale } from '../i18n/index.ts'
import type { LogLine, TurnItem } from '../host/wire'
import type { AgentEntry } from './model'
import type { AgentDetailData } from './AgentDetail'

function cleanInlineSummary(text: string): string | undefined {
  const first = text.split(/\r?\n/u).find((line) => line.trim().length > 0)?.trim() ?? ''
  if (!first) return undefined
  // Suppress raw structured dumps (JSON, XML, code fences, diff headers, read_file line-range banners)
  // from inline row summaries; the full output stays inspectable on expand.
  if (
    /^[{\[<`]/u.test(first) ||
    /^Showing lines \d+/iu.test(first) ||
    /^Command exited with code /iu.test(first) ||
    /^(?:diff --git|@@ |\+\+\+ |--- )/u.test(first)
  ) {
    return undefined
  }
  return first.length > 100 ? `${first.slice(0, 97)}…` : first
}

// Native engine subagents do not have a GOAT log. Project their recorded prompt, reply-only subagentActivity
// steps (from get_turn_item), progress fallback, and final response through the same timeline seam as a real thread;
// keep progress visible while the engine is still working.
export function nativeLines(agent: AgentEntry, data: Extract<AgentDetailData, { kind: 'available' }>, locale?: WebLocale): LogLine[] {
  const isActive = agent.lifecycle === 'running' || agent.lifecycle === 'queued'
  const startMs =
    agent.createdAt ??
    (agent.updatedAt !== null && data.durationMs != null && data.durationMs > 0
      ? Math.max(0, agent.updatedAt - data.durationMs)
      : (agent.updatedAt ?? 0))
  const endMs = isActive
    ? Math.max(startMs, agent.updatedAt ?? startMs)
    : data.durationMs != null && data.durationMs > 0
      ? startMs + data.durationMs
      : Math.max(startMs, agent.updatedAt ?? startMs)
  const at = new Date(startMs).toISOString()
  const endAt = new Date(endMs).toISOString()
  const threadId = agent.parentThreadId
  const runId = `native:${agent.key}`
  const promptText = data.task || agent.task || ''
  const promptTrimmed = promptText.trim()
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
      completedAt: status === 'running' ? null : eventAt,
      updatedAt: eventAt,
      ...body,
    } as TurnItem
    lines.push(make(eventAt, { type: 'item.completed', runId, engineLocator: null, item }))
  }

  const lines: LogLine[] = []
  if (promptTrimmed.length > 0) {
    lines.push(
      make(at, { type: 'input.accepted', inputId: 'prompt', from: { kind: 'user' }, mode: 'followup', text: promptText, clientRequestId: 'prompt' }),
    )
  }
  lines.push(
    make(at, { type: 'run.started', runId, inputIds: promptTrimmed.length > 0 ? ['prompt'] : [], generation: 1, engineRef: null }),
  )

  const activity = data.subagentActivity
  if (activity?.truncated) {
    pushItem(lines, at, 'activity-truncated', 'completed', null, {
      type: 'system_notice',
      message: webT('agents.transcript.truncated'),
      severity: 'info',
    })
  }

  const finalTrimmed = data.finalResponse?.trim() ?? ''
  const steps = activity?.steps ?? []
  const pendingTools: Array<{ readonly lineIndex: number; readonly rawName: string }> = []
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i]
    if (!step) continue
    const stepAt = step.at ?? at
    const text = step.text?.trim() ?? ''
    const tools = step.tools?.filter((name) => name.trim().length > 0) ?? []

    if (step.kind === 'input') {
      pendingTools.length = 0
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
      pendingTools.length = 0
      if (text && !(finalTrimmed.length > 0 && i === steps.length - 1 && text === finalTrimmed)) {
        const hasLaterContent = i < steps.length - 1 || finalTrimmed.length > 0 || tools.length > 0
        pushItem(lines, stepAt, `step-model-${i}`, step.error ? 'failed' : 'completed', step.model ?? null, {
          type: 'assistant_message',
          messageId: `step-model-${i}`,
          phase: hasLaterContent ? 'commentary' : 'final_answer',
          text: step.text ?? text,
          streaming: false,
        })
      }
      for (let t = 0; t < tools.length; t++) {
        const rawToolName = tools[t] ?? 'Tool'
        const displayName = humanizeToolName(rawToolName, { active: false, locale }).label
        pushItem(lines, stepAt, `step-model-tool-${i}-${t}`, step.error ? 'failed' : 'completed', displayName, {
          type: 'dynamic_tool',
          toolName: rawToolName,
          input: {},
        })
        pendingTools.push({ lineIndex: lines.length - 1, rawName: rawToolName })
      }
      continue
    }

    if (step.kind === 'tool_output') {
      const cleanedText = stripAgentOutputBoilerplate(text)
      const toolLabel =
        tools.length > 0
          ? tools.map((name) => humanizeToolName(name, { active: false, locale }).label).join(', ')
          : step.error
            ? webT('agents.transcript.toolFailed')
            : webT('agents.transcript.toolOutput')
      const summary = cleanInlineSummary(cleanedText)
      // Fold preceding model tool invocations + their matching tool_output steps in FIFO order
      // so parallel batches (e.g. 6 read_file calls + 6 GENERIC outputs) fold 1-to-1 without
      // emitting raw orphan "Tool output" rows.
      const matchIdx =
        tools.length === 1
          ? pendingTools.findIndex((entry) => entry.rawName === tools[0])
          : pendingTools.length > 0
            ? 0
            : -1
      const pending = matchIdx >= 0 ? pendingTools.splice(matchIdx, 1)[0] : undefined
      const prevLine = pending !== undefined ? lines[pending.lineIndex] : undefined
      if (
        pending !== undefined &&
        prevLine?.type === 'item.completed' &&
        isKnownTurnItem(prevLine.item) &&
        prevLine.item.type === 'dynamic_tool' &&
        prevLine.item.output === undefined
      ) {
        lines[pending.lineIndex] = {
          ...prevLine,
          item: {
            ...prevLine.item,
            status: step.error ? 'failed' : prevLine.item.status,
            ...(cleanedText ? { output: cleanedText } : {}),
            ...(summary ? { toolSummary: summary } : {}),
          },
        } as LogLine
        continue
      }
      pushItem(lines, stepAt, `step-tool-${i}`, step.error ? 'failed' : 'completed', toolLabel, {
        type: 'dynamic_tool',
        toolName: tools[0] ?? toolLabel,
        input: {},
        ...(cleanedText ? { output: cleanedText } : {}),
        ...(summary ? { toolSummary: summary } : {}),
      })
      continue
    }

    pendingTools.length = 0
    const fallbackText = text || tools.map((name) => humanizeToolName(name, { active: false, locale }).label).join(', ')
    if (fallbackText) {
      pushItem(lines, stepAt, `step-other-${i}`, step.error ? 'failed' : 'completed', null, {
        type: 'system_notice',
        message: fallbackText,
        severity: step.error ? 'warning' : 'info',
      })
    }
  }

  // Progress fallback when no structured steps are recorded yet (historical/older native subagent
  // or mid-turn before the first tool/model step completes): project cleanly inside the timeline.
  const activityTrimmed = stripAgentOutputBoilerplate(data.activity?.trim() ?? '')
  if (steps.length === 0 && activityTrimmed.length > 0 && activityTrimmed !== finalTrimmed) {
    const rawFirstLine = activityTrimmed.split(/\r?\n/)[0]?.slice(0, 140) || activityTrimmed
    const firstLine = humanizeToolName(rawFirstLine, { active: isActive, locale }).label
    pushItem(lines, endAt, 'native-progress', isActive ? 'running' : 'completed', firstLine, {
      type: 'dynamic_tool',
      toolName: firstLine,
      input: {},
      ...(activityTrimmed !== rawFirstLine ? { output: activityTrimmed } : {}),
    })
  }

  if (data.finalResponse) {
    pushItem(lines, endAt, 'result', 'completed', null, {
      type: 'assistant_message',
      messageId: 'result',
      phase: 'final_answer',
      text: data.finalResponse,
      streaming: false,
    })
  }
  if (!isActive) {
    lines.push(
      make(endAt, {
        type: 'run.finished',
        runId,
        outcome: agent.lifecycle === 'failed' ? 'failed' : agent.lifecycle === 'interrupted' ? 'cancelled' : 'completed',
      }),
    )
  }
  return lines
}

export function AgentTranscript({ agent, data, onOpenThread, scrollToEndDock = null }: { agent: AgentEntry; data: Extract<AgentDetailData, { kind: 'available' }>; onOpenThread: (threadId: string) => void; scrollToEndDock?: HTMLElement | null }) {
  const native = nativeLines(agent, data, useWebLocale())
  const thread = data.thread
  // Provider-native subagents have no GOAT child thread card; using a non-colliding synthetic
  // timeline id prevents V1ThreadTimeline from reading the parent thread's live running card
  // and rendering a phantom Working/Thinking spinner on completed native subagents.
  const timelineThreadId = thread
    ? (agent.viewThreadId ?? agent.childThreadId ?? agent.parentThreadId)
    : agent.key.startsWith('native:') ? agent.key : `native:${agent.key}`
  const nativeSettled = agent.lifecycle !== 'running' && agent.lifecycle !== 'queued'
  return (
    <V1Boundary data-timeline={timelineThreadId} style={{ display: 'flex', flex: 1, flexDirection: 'column', minHeight: 0, minWidth: 0 }}>
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 top-0 z-10 h-3 bg-gradient-to-b from-background to-transparent"
        />
        {/* A read view of the child: Edit from here and Restore live in the child thread's own view, so this never
            reads the child's checkpoint list (a remote child's read failed into "Checkpoints didn't load · Retry"). */}
        <V1ThreadTimeline
          threadId={timelineThreadId}
          enableCheckpointRollback={false}
          lines={thread?.lines ?? native}
          streaming={thread?.streaming ?? {}}
          {...(thread
            ? { running: thread.running, streamKinds: thread.streamKinds, ...(thread.cwd ? { cwd: thread.cwd } : {}), ...(thread.stopped !== undefined ? { stopped: thread.stopped } : {}),
              ...(thread.foldedTurns ? { foldedTurns: thread.foldedTurns, foldPages: thread.foldPages, onExpandFoldedTurn: thread.onExpandFoldedTurn } : {}) }
            : { stopped: nativeSettled })}
          onOpenThread={onOpenThread}
          scrollToEndDock={scrollToEndDock}
        />
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 bottom-0 z-10 h-4 bg-gradient-to-t from-background to-transparent"
        />
      </div>
    </V1Boundary>
  )
}
