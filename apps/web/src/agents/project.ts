import { isNewerSubagentRecord } from '@goat2/client'
import { isItemOfWork } from '@goat2/client/ending-work'
import { isKnownTurnItem } from '@goat2/contracts-rs'
import { type HostState } from '../host/store.ts'
import { deriveThreadCached } from '../host/HostProvider.tsx'
import { threadKey, threadKeyParts } from '../host/threadIdentity.ts'
import type { ThreadCard, TurnItem } from '../host/wire.ts'
import { cardNeedsYouCount } from '../requests/needsYouCount.ts'
import { isFailedStartHold } from '../host/cardSelectors.ts'
import { liveWorkDriver } from '@goat2/client/runtime/state/liveWork'
import { nativeAgentKey, workflowAgentsOf } from './workflowAgents.ts'
import type { AgentEntry, AgentLifecycle, AgentProjection, NativeAgentRecord, RecoveredNativeSnapshot } from './model.ts'

const isRemoteDelegatedChildOf = (card: ThreadCard, parentThreadId: string): boolean => {
  if ((!card.machine && card.id === parentThreadId) || card.parent !== null) return false
  const launcher = card.launchedBy
  if (!launcher || launcher.threadId !== parentThreadId || launcher.via !== 'delegate_task') return false
  return launcher.kind === undefined || launcher.kind === null || launcher.kind === 'launch'
}
const peerLabelOf = (card: ThreadCard): string | null => {
  const name = card.machine?.name?.trim()
  if (name) return name
  const nodeId = card.machine?.nodeId?.trim()
  return nodeId || null
}

const time = (value: string | null | undefined): number | null => {
  if (!value) return null
  const result = Date.parse(value)
  return Number.isFinite(result) ? result : null
}
const lifecycle = (status: string): AgentLifecycle => {
  switch (status) {
    case 'queued': return 'queued'
    case 'pending': case 'running': case 'waiting': case 'needs_you': return 'running'
    case 'completed': return 'done'
    case 'failed': return 'failed'
    case 'cancelled': case 'interrupted': case 'interrupted_by_restart': case 'stopped_by_person': return 'interrupted'
    default: return 'unknown'
  }
}
const terminal = (status: string) => ['done', 'failed', 'interrupted'].includes(lifecycle(status))
const keyOf = (driver: string, id: string) => JSON.stringify([driver, id])
/** Earliest of two start times where 0 means unknown. */
const earliest = (a: number, b: number) => a > 0 && b > 0 ? Math.min(a, b) : a || b
type ExtendedChildCounts = { total: number; running: number; needsYou: number; failed: number; done: number }
function extendedChildCounts(value: { total: number; running: number } | undefined): value is ExtendedChildCounts {
  if (!value) return false
  const extra = value as Partial<ExtendedChildCounts>
  return typeof extra.needsYou === 'number' && typeof extra.failed === 'number' && typeof extra.done === 'number'
}

export function projectAgents({ state, parentThreadId, recoveredNative, snapshotNative, running }: {
  state: HostState; parentThreadId: string; recoveredNative: RecoveredNativeSnapshot; snapshotNative?: RecoveredNativeSnapshot; running?: { epoch: string; items: Readonly<Record<string, TurnItem>> }
}): AgentProjection {
  const view = state.threads[parentThreadId]
  const parentRef = threadKeyParts(parentThreadId)
  const parentId = parentRef?.threadId ?? parentThreadId
  const epoch = view?.cursor?.epoch
  const valid = !!epoch && (!state.cards[parentThreadId] || state.cards[parentThreadId].epoch === epoch)
  const loading = !valid || !view?.caughtUp || !state.cardsCaughtUp
  const details = new Map<string, { task: string | null; summary: string | null; at: number | null; status: string | null }>()
  const childDrivers = new Map<string, string>()
  const noteChildDriver = (childThreadId: string | null, driver: string | null | undefined) => {
    const trimmed = driver?.trim()
    if (childThreadId && trimmed) childDrivers.set(childThreadId, trimmed)
  }
  if (valid && view) {
    if (snapshotNative?.epoch === epoch) {
      for (const record of snapshotNative.entries.values()) noteChildDriver(record.childThreadId, record.driver)
    }
    if (recoveredNative.epoch === epoch) {
      for (const record of recoveredNative.entries.values()) noteChildDriver(record.childThreadId, record.driver)
    }
    for (const line of view.lines) {
      // The host records child.started again for every later round (thread.send, a message typed into the child) with
      // that message as its task. Like GOAT 1's subagent prompt, the task stays the one the child was started with; the
      // time is the current round's, so elapsed matches the child's timeline ("Working for ...").
      if (line.type === 'child.started') details.set(line.childThreadId, { task: details.get(line.childThreadId)?.task ?? line.task, summary: null, at: time(line.at), status: null })
      if (line.type === 'child.reported') {
        const old = details.get(line.childThreadId)
        details.set(line.childThreadId, { task: old?.task ?? null, summary: line.summary, at: old?.at ?? null, status: line.status })
      }
      if (line.type === 'item.completed' && isKnownTurnItem(line.item) && line.item.type === 'subagent' && line.item.threadId === parentId) {
        noteChildDriver(line.item.childThreadId, line.item.driver)
      }
    }
    if (running?.epoch === epoch) {
      for (const item of Object.values(running.items)) {
        if (isKnownTurnItem(item) && item.type === 'subagent' && item.threadId === parentId) {
          noteChildDriver(item.childThreadId, item.driver)
        }
      }
    }
  }
  const toAppEntry = (card: ThreadCard, remote: boolean): AgentEntry => {
    const detail = details.get(card.id)
    const archived = card.archivedAt !== null
    // C5-9: absent is unknown on old cards and no active run once the current store has refreshed them.
    const activeRunId = card.activeRunId
    const status = archived ? card.latestRunOutcome ?? detail?.status ?? 'unknown'
      : activeRunId ? 'running'
      // A run whose engine could not start is a failed child, never one waiting on the person (failed-marks.md).
      : isFailedStartHold(card) ? 'failed'
      : card.status === 'needs_you' ? 'unknown'
      : card.status === 'idle' ? card.latestRunOutcome ?? detail?.status ?? 'unknown' : card.status
    const remotePeerLabel = remote ? peerLabelOf(card) : null
    return { key: `thread:${threadKey(card.id, card.machine)}`, origin: 'app_owned', parentThreadId, childThreadId: card.id, viewThreadId: threadKey(card.id, card.machine), itemId: null, runId: activeRunId || null,
      driver: childDrivers.get(card.id) ?? (card.engine.providerInstanceId || null), subagentId: null,
      title: card.title, task: detail?.task ?? null, providerInstanceId: card.engine.providerInstanceId, model: card.engine.modelSelection.model,
      effort: null, lifecycle: lifecycle(status), needsYou: !archived && cardNeedsYouCount(card) > 0, createdAt: detail?.at ?? null,
      updatedAt: time(card.updatedAt), summary: detail?.summary ?? card.latestAnswerExcerpt ?? null, canOpen: true, canStop: !archived && !card.fenced && !!activeRunId, canOpenDetail: true,
      ...(remotePeerLabel ? { remotePeerLabel } : {}) }
  }
  const allCards = Object.values(state.cards)
  const localEntries: AgentEntry[] = allCards.filter(card => card.parent?.threadId === parentId && (card.machine?.nodeId ?? null) === (parentRef?.nodeId ?? null)).map(card => toAppEntry(card, false))
  const remoteEntries: AgentEntry[] = allCards.filter(card => isRemoteDelegatedChildOf(card, parentId) && (!parentRef || card.launchedBy?.environmentId === parentRef.nodeId)).map(card => toAppEntry(card, true))
  const entries: AgentEntry[] = [...localEntries, ...remoteEntries]
  const parentCounts = state.cards[parentThreadId]?.children
  const localAppCounts = extendedChildCounts(parentCounts) ? parentCounts : {
    total: parentCounts?.total ?? localEntries.length, running: parentCounts?.running ?? localEntries.filter(e => e.lifecycle === 'running').length, needsYou: localEntries.filter(e => e.needsYou).length,
    failed: localEntries.filter(e => e.lifecycle === 'failed').length, done: localEntries.filter(e => e.lifecycle === 'done').length,
  }
  const appCounts = {
    total: localAppCounts.total + remoteEntries.length,
    running: localAppCounts.running + remoteEntries.filter(e => e.lifecycle === 'running').length,
    needsYou: localAppCounts.needsYou + remoteEntries.filter(e => e.needsYou).length,
    failed: localAppCounts.failed + remoteEntries.filter(e => e.lifecycle === 'failed').length,
    done: localAppCounts.done + remoteEntries.filter(e => e.lifecycle === 'done').length,
  }
  const appEntryCount = entries.length
  const cards = new Set(entries.map(entry => entry.childThreadId))
  const candidates = new Map<string, NativeAgentRecord>()
  const itemKeys = new Map<string, string>()
  const add = (record: NativeAgentRecord) => {
    if (!valid || record.epoch !== epoch) return
    const key = keyOf(record.driver, record.subagentId)
    const old = candidates.get(key)
    if (old && old.nativeKey === record.nativeKey && old.runId === record.runId && old.lastSeq === record.lastSeq
      && (!old.itemId || !record.itemId || old.itemId === record.itemId)) {
      candidates.set(key, { ...old, parentItemId: old.parentItemId ?? record.parentItemId ?? null, itemId: old.itemId || record.itemId, firstItemId: old.firstItemId || record.firstItemId,
        ordinal: old.ordinal ?? record.ordinal ?? null, childThreadId: old.childThreadId ?? record.childThreadId,
        title: old.title ?? record.title, task: old.task ?? record.task, provider: old.provider ?? record.provider,
        model: old.model ?? record.model, summary: old.summary ?? record.summary ?? null,
        // The same event seen twice: a native summary carries the fold's log times (often 1 ms apart), the loaded item
        // its real startedAt/updatedAt. Keep the widest known span so a finished agent never reads "1ms".
        firstAt: earliest(old.firstAt, record.firstAt), lastAt: Math.max(old.lastAt, record.lastAt) })
      return
    }
    const newer = !old || isNewerSubagentRecord(
      { lastSeq: old.lastSeq, updatedAtMs: old.lastAt, isTerminal: terminal(old.status) },
      { lastSeq: record.lastSeq, updatedAtMs: record.lastAt, isTerminal: terminal(record.status) },
    )
    if (!old) candidates.set(key, record)
    else if (newer) candidates.set(key, { ...record, firstItemId: old.firstItemId || record.firstItemId })
    else if (!old.firstItemId && record.firstItemId) candidates.set(key, { ...old, firstItemId: record.firstItemId })
  }
  if (valid && snapshotNative?.epoch === epoch) for (const record of snapshotNative.entries.values()) add(record)
  if (valid && recoveredNative.epoch === epoch) for (const record of recoveredNative.entries.values()) add(record)
  const fromItem = (item: TurnItem, seq: number): NativeAgentRecord | null => {
    if (!isKnownTurnItem(item) || item.type !== 'subagent' || item.origin !== 'provider_native' || item.threadId !== parentId) return null
    if (!epoch) return null
    return { epoch, nativeKey: keyOf(item.driver, item.subagentId), itemId: item.id, parentItemId: item.parentItemId, runId: item.runId, ordinal: item.ordinal, driver: item.driver, subagentId: item.subagentId,
      childThreadId: item.childThreadId, status: item.status, title: item.title, task: item.prompt, provider: item.providerInstanceId, model: item.model ?? null, summary: item.result ?? item.progress ?? null,
      firstSeq: seq, lastSeq: seq, firstAt: time(item.startedAt) ?? time(item.updatedAt) ?? 0, lastAt: time(item.updatedAt) ?? 0 }
  }
  if (valid && view) for (const line of view.lines) if (line.type === 'item.completed') {
    const record = fromItem(line.item, line.seq)
    if (record) { itemKeys.set(record.itemId, record.nativeKey); add(record) }
  }
  if (valid && running?.epoch === epoch) for (const item of Object.values(running.items)) {
    const record = fromItem(item, 0)
    if (!record) continue
    const old = candidates.get(keyOf(record.driver, record.subagentId))
    const currentRun = !!record.runId && record.runId === state.cards[parentThreadId]?.activeRunId
    const newItem = !!old?.itemId && !!record.itemId && old.itemId !== record.itemId
    const advancesCurrentRun = old != null && currentRun && newItem && lifecycle(record.status) === 'running'
      && (old.runId !== record.runId || (old.ordinal != null && record.ordinal != null && record.ordinal >= old.ordinal))
    const reopensSameItem = !!old && old.status === 'completed' && lifecycle(record.status) === 'running'
      && !!record.itemId && record.itemId === old.itemId && record.runId === old.runId && record.lastAt > old.lastAt
    if (old && !advancesCurrentRun && !reopensSameItem && (terminal(old.status) || newItem || (old.runId && record.runId && old.runId !== record.runId) || old.lastAt > record.lastAt)) continue
    candidates.set(keyOf(record.driver, record.subagentId), old ? { ...record, firstItemId: old.firstItemId || old.itemId, firstSeq: old.firstSeq, lastSeq: old.lastSeq, firstAt: old.firstAt } : record)
  }
  // The host lists what runs now, also after its run ended, where the log and the running items know nothing of it.
  const workflowAgents = valid && view ? workflowAgentsOf({ threadId: parentThreadId, providerInstanceId: state.cards[parentThreadId]?.engine.providerInstanceId ?? null,
    liveWork: view.liveWork, endingWork: view.endingWork, running: running?.epoch === epoch ? running.items : {}, lines: view.lines }) : null
  const ending = new Set<string>()
  for (const { work, ending: ended } of epoch && workflowAgents ? workflowAgents.current : []) {
    if (workflowAgents?.memberIds.has(work.taskId)) continue
    const driver = liveWorkDriver(work), nativeKey = keyOf(driver, work.taskId), at = time(work.updatedAt) ?? 0
    const known = candidates.get(nativeKey)
    // An engine may use an agent's id again: what the earlier call was asked and did is not this call's.
    const old = known && isItemOfWork(work, { id: known.itemId, runId: known.runId ?? null }) ? known : undefined
    if (old && terminal(old.status) && old.lastAt >= at) continue
    if (ended) ending.add(work.taskId)
    candidates.set(nativeKey, { epoch: epoch ?? '', nativeKey, itemId: work.itemId ?? old?.itemId ?? '', firstItemId: known?.firstItemId || known?.itemId, ordinal: old?.ordinal ?? null,
      ...(work.parentTaskId ? { parentTaskId: work.parentTaskId } : {}), parentItemId: old?.parentItemId ?? null,
      runId: work.runId ?? old?.runId ?? null, driver, subagentId: work.taskId, childThreadId: old?.childThreadId ?? null, status: work.status,
      title: work.workflow?.workflowName ?? work.title ?? old?.title ?? null, task: old?.task ?? null,
      provider: old?.provider ?? state.cards[parentThreadId]?.engine.providerInstanceId ?? null, model: old?.model ?? null, summary: work.progress ?? work.lastToolSummary ?? old?.summary ?? null,
      firstSeq: old?.firstSeq ?? 0, lastSeq: old?.lastSeq ?? 0, firstAt: earliest(old?.firstAt ?? 0, time(work.startedAt) ?? 0), lastAt: at })
  }
  const derived = valid ? deriveThreadCached(view) : null
  const requestItems = new Set((derived?.openRequests ?? []).flatMap(request => {
    const item = request.item ?? derived?.requestItems[request.requestId]
    return [request.itemId, item?.parentItemId].filter((id): id is string => !!id)
  }))
  const requestKeys = new Set([...requestItems].map(id => itemKeys.get(id)).filter((key): key is string => !!key))
  for (const record of candidates.values()) {
    if (record.childThreadId && cards.has(record.childThreadId)) continue
    const workflow = workflowAgents?.workflows.get(record.subagentId)
    entries.push({ key: nativeAgentKey(parentThreadId, record.driver, record.subagentId), ...(workflow ? { isWorkflow: true as const } : {}), origin: 'provider_native', parentThreadId,
      ...(record.parentItemId ? { parentItemId: record.parentItemId } : {}),
      ...(record.parentTaskId ? { parentTaskId: record.parentTaskId } : {}),
      childThreadId: record.childThreadId, itemId: record.itemId || null, runId: record.runId || null, driver: record.driver, subagentId: record.subagentId, title: workflow?.run.workflowName ?? record.title,
      // A workflow's prompt is its script.
      task: workflow ? null : record.task, providerInstanceId: record.provider, model: record.model, effort: null, lifecycle: lifecycle(record.status), needsYou: (!!record.itemId && requestItems.has(record.itemId)) || (!!record.firstItemId && requestItems.has(record.firstItemId)) || requestKeys.has(keyOf(record.driver, record.subagentId)),
      createdAt: record.firstAt > 0 && (lifecycle(record.status) === 'running' || record.firstAt < record.lastAt) ? record.firstAt : null, updatedAt: record.lastAt, summary: record.summary ?? null, canOpen: false, canStop: !!record.runId && !ending.has(record.subagentId) && ['pending', 'running', 'waiting'].includes(record.status), canOpenDetail: true })
  }
  if (workflowAgents) entries.push(...workflowAgents.entries)
  const nativeAgentsDropped = valid && recoveredNative.epoch === epoch ? recoveredNative.truncatedCount : 0
  const nativeEntries = entries.slice(appEntryCount)
  const counts = { total: appCounts.total + nativeEntries.length, running: appCounts.running + nativeEntries.filter(e => e.lifecycle === 'running').length,
    needsYou: appCounts.needsYou + nativeEntries.filter(e => e.needsYou).length, failed: appCounts.failed + nativeEntries.filter(e => e.lifecycle === 'failed').length,
    done: appCounts.done + nativeEntries.filter(e => e.lifecycle === 'done').length }
  const complete = !loading && appCounts.total === appEntryCount && recoveredNative.epoch === epoch && recoveredNative.complete && nativeAgentsDropped === 0
  return { entries, counts, loading, stale: !valid, complete, nativeAgentsTruncated: nativeAgentsDropped > 0, nativeAgentsDropped, sourceRevision: view?.cursor?.seq ?? 0 }
}
