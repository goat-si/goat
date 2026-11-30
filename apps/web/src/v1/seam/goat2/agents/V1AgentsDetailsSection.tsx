import type { ThreadCard } from '@goat2/contracts-rs'
import { useRightPanelStore } from '../../../rightPanelStore'
import { rightPanelThreadRef } from '../rightPanel/V1ThreadRightPanel'
import { useOptionalHostClient } from '../../../../host/HostProvider'
import { useAgents } from '../../../../agents/useAgents'
import { ThreadDetailsSection } from '../../../components/chat/ThreadDetailsSection'
import { ThreadDetailsControl } from '../../../components/chat/ThreadDetailsControl'
import { BotIcon, CornerLeftUpIcon } from '../../../components/solar'

export function V1AgentsDetailsSection({ threadId, card, cards, onOpenThread }: {
  threadId: string; card: ThreadCard; cards: Readonly<Record<string, ThreadCard>>; onOpenThread: (threadId: string) => void
}) {
  const children = Object.values(cards).filter(child => child.parent?.threadId === threadId)
  const client = useOptionalHostClient()
  const projection = useAgents(client, threadId)
  const needsYou = client ? projection.counts.needsYou : children.filter(child => child.needsYou !== null || child.status === 'needs_you').length
  const count = client ? projection.counts.total : Math.max(card.children.total, children.length)
  const parent = card.parent ? cards[card.parent.threadId] : undefined
  return <ThreadDetailsSection headingId="thread-details-lineage-heading" title="Lineage">
    {card.parent && <ThreadDetailsControl onClick={() => onOpenThread(card.parent!.threadId)}><CornerLeftUpIcon />{parent?.title ?? 'Parent thread'}</ThreadDetailsControl>}
    <ThreadDetailsControl onClick={() => useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId))}>
      <BotIcon /> <span>Previous agents </span><span className="rounded-full bg-muted px-1.5 text-2xs tabular-nums">{count}</span>{needsYou > 0 && <><span aria-hidden="true" className="size-2 rounded-full bg-blue-500" /><span>{needsYou} need you</span></>}
    </ThreadDetailsControl>
  </ThreadDetailsSection>
}
