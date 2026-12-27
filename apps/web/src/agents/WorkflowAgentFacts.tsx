// What is known of a workflow's agent without its transcript: its last state from the workflow's snapshot.
import '../i18n/groups/workflow.ts'
import { formatTokens } from '@goat2/client/runtime/shared/formatTokens'
import { useWebLocale, useWebT } from '../i18n/index.ts'
import { localizeDurationText } from '../durationText.ts'
import { formatDuration } from '@goat2/client/orchestration-timing'
import type { AgentEntry } from './model.ts'
import { V1AgentTimeLabel } from './V1AgentTimeLabel.tsx'

export function WorkflowAgentFacts({ agent }: { readonly agent: AgentEntry }) {
  const t = useWebT()
  const locale = useWebLocale()
  const tool = [agent.lastToolName, agent.lastToolSummary].filter(Boolean).join(' · ') || null
  const running = agent.lifecycle === 'running'
  const facts = [
    { key: 'error', name: t('workflow.facts.error'), value: agent.error ?? null },
    { key: 'tool', name: t('workflow.facts.tool'), value: tool ?? (running ? t('workflow.facts.none') : null) },
    { key: 'elapsed', name: t('workflow.facts.elapsed'), value: running && agent.createdAt !== null
      ? <V1AgentTimeLabel startedAt={agent.createdAt} live />
      : agent.durationMs != null ? localizeDurationText(formatDuration(agent.durationMs), locale) : null },
    { key: 'tokens', name: t('workflow.facts.tokens'), value: agent.tokens != null ? formatTokens(agent.tokens) : null },
    { key: 'toolCalls', name: t('workflow.facts.toolCalls'), value: agent.toolCalls != null ? String(agent.toolCalls) : null },
    { key: 'model', name: t('workflow.facts.model'), value: agent.model },
  ].filter(fact => fact.value !== null)
  return (
    <div data-workflow-agent-facts="" className="flex-1 overflow-y-auto p-4 text-sm break-keep [overflow-wrap:anywhere]">
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2">
        {facts.map(fact => (
          <div key={fact.key} className="contents">
            <dt className="text-(--fg-muted)">{fact.name}</dt>
            <dd className={`tabular-nums ${fact.key === 'error' ? 'text-(--signal-danger)' : 'text-(--fg-primary)'}`}>{fact.value}</dd>
          </div>
        ))}
      </dl>
      {agent.lifecycle !== 'queued' && <p className="mt-4 text-xs text-(--fg-muted)">{t('workflow.facts.note')}</p>}
    </div>
  )
}
