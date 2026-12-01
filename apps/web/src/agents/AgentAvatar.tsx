import { V1BotFaceAt, V1AgentProviderIcon } from '@v1/surfaces'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import type { AgentEntry } from './model'

export function NeedsYouDot() {
  return (
    <span
      aria-hidden="true"
      data-needs-you-dot
      style={{ display: 'inline-block', width: 6, height: 6, borderRadius: '50%', backgroundColor: 'var(--goat2-accent-blue, #0169CC)', flexShrink: 0 }}
    />
  )
}

export function AgentAvatar({ agent, provider = null, bot = null }: {
  agent: AgentEntry
  provider?: ServerProviderEntry | null
  bot?: BotProfile | null
}) {
  if (agent.origin === 'provider_native') {
    return <V1AgentProviderIcon provider={provider} driver={agent.driver} />
  }
  return (
    <V1BotFaceAt
      shape={bot?.face.shape ?? 'squircle'}
      color={bot?.face.color ?? 'slate'}
      main={bot?.role === 'main'}
      size={16}
      place="list"
      state={agent.needsYou ? 'waiting' : agent.lifecycle === 'running' ? 'working' : agent.lifecycle === 'failed' ? 'failed' : 'idle'}
    />
  )
}
