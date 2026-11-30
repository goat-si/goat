import type { AgentEntry } from './model.ts'

type Row = { readonly kind: string; readonly id: string }
type Target = { readonly threadId?: string }
type Projected = { readonly sourceThreadId?: string; readonly item?: { readonly type?: string; readonly driver?: unknown; readonly subagentId?: string | null; readonly childThreadId?: string | null } }
type Fields = { readonly targets?: readonly Target[]; readonly projectedItem?: Projected; readonly subagents?: readonly Projected[] }

/** Suppress only rows represented by the agent projection, retaining untouched row references. */
export function createAgentRowsFilter(entries: readonly AgentEntry[]) {
  return <R extends Row>(rows: R[]): R[] => {
    let changed = false
    const result: R[] = []
    for (const row of rows) {
      const fields = row as Row & Fields
      if (row.kind === 'thread-cards' && fields.targets) {
        const targets = fields.targets.filter(target => !entries.some(entry => entry.childThreadId !== null && entry.childThreadId === target.threadId))
        if (targets.length !== fields.targets.length) {
          changed = true
          if (targets.length) result.push({ ...row, targets })
          continue
        }
      }
      if (row.kind === 'event' && fields.projectedItem?.item?.type === 'subagent') {
        const original = fields.subagents ?? [fields.projectedItem]
        const remaining = original.filter(projected => {
          const item = projected.item
          if (item?.type !== 'subagent') return true
          return !entries.some(entry => entry.parentThreadId === projected.sourceThreadId &&
            ((entry.driver === item.driver && entry.subagentId === item.subagentId && entry.subagentId !== null) ||
              (item.childThreadId != null && entry.childThreadId === item.childThreadId)))
        })
        if (remaining.length !== original.length) {
          changed = true
          if (remaining.length) result.push({ ...row, projectedItem: remaining[0]!, subagents: remaining })
          continue
        }
      }
      result.push(row)
    }
    return changed ? result : rows
  }
}
