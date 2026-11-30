import type { AgentProjection } from './model'
import { NeedsYouDot } from './AgentAvatar'

export function AgentRunningChip({ projection, onReveal }: {
  projection: AgentProjection & { readonly nativeAgentsDropped?: number }
  onReveal: () => void
}) {
  const { total, running, needsYou } = projection.counts
  if ((total < 4 && projection.complete && !(projection.nativeAgentsDropped ?? 0)) || (!running && !needsYou)) return null
  return (
    <button type="button" data-testid="agent-running-chip" onClick={onReveal}
      className="flex items-center gap-1.5 rounded-full border border-border bg-background px-3 py-1 text-sm text-foreground"
      aria-label={`${running} running, ${needsYou} need you; show agents`}>
      <span>{running} running</span>
      {needsYou > 0 && <><NeedsYouDot /><span>{needsYou} need you</span></>}
      <span aria-hidden="true">↑</span>
    </button>
  )
}
