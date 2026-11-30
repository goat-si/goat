import type { ThreadCard } from '@goat2/contracts-rs'
import { useRightPanelStore } from '../../../rightPanelStore'
import { rightPanelThreadRef } from '../rightPanel/V1ThreadRightPanel'
import { useOptionalHostClient } from '../../../../host/HostProvider'
import { useAgents } from '../../../../agents/useAgents'

export function V1AgentsDetailsSection({ threadId, card, cards, onOpenThread }: {
  threadId: string; card: ThreadCard; cards: Readonly<Record<string, ThreadCard>>; onOpenThread: (threadId: string) => void
}) {
  const children = Object.values(cards).filter(child => child.parent?.threadId === threadId)
  const client = useOptionalHostClient()
  const projection = useAgents(client, threadId)
  const needsYou = client ? projection.counts.needsYou : children.filter(child => child.needsYou !== null || child.status === 'needs_you').length
  const count = client ? projection.counts.total : Math.max(card.children.total, children.length)
  const parent = card.parent ? cards[card.parent.threadId] : undefined
  return <section className="space-y-2 text-sm">
    <h3 className="font-medium">Lineage</h3>
    {card.parent && <button type="button" className="block text-left" onClick={() => onOpenThread(card.parent!.threadId)}>{parent?.title ?? 'Parent thread'}</button>}
    <button type="button" className="flex items-center gap-2" onClick={() => useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId))}>
      Previous agents {count}{needsYou > 0 && <><span aria-hidden="true" className="size-2 rounded-full bg-blue-500" /><span>{needsYou} need you</span></>}
    </button>
  </section>
}
