import { V1BotFaceAt, V1AgentProviderIcon } from '../surfaces.ts'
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
  const avatarState = agent.needsYou
    ? 'waiting'
    : agent.lifecycle === 'running' || agent.lifecycle === 'queued'
      ? 'working'
      : agent.lifecycle === 'failed'
        ? 'failed'
        : 'idle'

  if (agent.origin === 'app_owned' && bot?.role === 'main' && !agent.providerInstanceId && !provider && !agent.driver) {
    return (
      <V1BotFaceAt
        shape={bot.face.shape}
        color={bot.face.color}
        imageUrl={bot.face.imageUrl}
        imageCrop={bot.face.imageCrop}
        main
        size={16}
        place="list"
        state={avatarState}
        seed={bot.botId}
      />
    )
  }

  const driver = provider?.driver ?? agent.driver ?? agent.providerInstanceId ?? null
  return (
    <span className="relative inline-flex shrink-0 items-center justify-center" data-agent-avatar={avatarState}>
      <V1AgentProviderIcon provider={provider} driver={driver} />
      {avatarState !== 'idle' && (
        <span
          aria-hidden="true"
          data-agent-avatar-status={avatarState}
          className={`pointer-events-none absolute -bottom-0.5 -right-0.5 z-40 size-2 rounded-full ring-2 ring-background ${avatarState === 'working' ? 'bg-foreground/60' : avatarState === 'failed' ? 'bg-destructive' : ''}`}
          style={avatarState === 'waiting' ? { backgroundColor: 'var(--goat2-accent-blue, #0169CC)' } : undefined}
        />
      )}
    </span>
  )
}
