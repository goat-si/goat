import type { AgentEntry } from './model.ts'

type Row = { readonly kind: string; readonly id: string }
type Target = { readonly threadId?: string }
type Fields = { readonly targets?: readonly Target[] }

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
      result.push(row)
    }
    return changed ? result : rows
  }
}
