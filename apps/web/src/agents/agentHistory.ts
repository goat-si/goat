import { isKnownTurnItem } from '@goat2/contracts-rs'
import type { HostClient } from '../host/client.ts'
import { threadKeyParts } from '../host/threadIdentity.ts'
import type { LogLine } from '../host/wire.ts'
import type { NativeAgentRecord } from './model.ts'
import { getAgentProjectionStore, type RecoveryGeneration } from './projectionStore.ts'
import { webT } from "../i18n/index.ts";

const active = (status: string) => ['idle', 'pending', 'running', 'waiting'].includes(status)
const timestamp = (value: string | null) => value ? (Date.parse(value) || 0) : 0
const sameGeneration = (a: RecoveryGeneration | null, b: RecoveryGeneration) =>
  a?.epoch === b.epoch && a.generation === b.generation

/** A visible Agents surface owns one controller. Call start on mount and close on unmount. */
export class AgentHistoryRecovery {
  private visible = false
  private unsubscribe: (() => void) | null = null
  private current: { token: RecoveryGeneration; cancel: (() => void) | null } | null = null
  private failedGeneration: RecoveryGeneration | null = null
  private completedGeneration: RecoveryGeneration | null = null
  private readonly store
  private readonly client: HostClient
  private readonly threadId: string
  private readonly onError: (error: Error) => void

  constructor(client: HostClient, threadId: string, onError: (error: Error) => void = () => {}) {
    this.client = client
    this.threadId = threadId
    this.onError = onError
    this.store = getAgentProjectionStore(client, threadId)
  }

  start() {
    if (this.visible) return
    this.visible = true
    this.failedGeneration = null
    this.unsubscribe = this.client.subscribe(this.update)
    this.update()
  }

  close() {
    this.visible = false
    this.unsubscribe?.(); this.unsubscribe = null
    this.cancelCurrent()
  }

  retry() {
    const token = this.store.getRecoveryGeneration()
    if (!this.visible || this.current || !token || !sameGeneration(this.failedGeneration, token)) return
    this.failedGeneration = null
    this.update()
  }

  private cancelCurrent() {
    const current = this.current
    this.current = null
    current?.cancel?.()
  }

  private update = () => {
    if (!this.visible) return
    const token = this.store.getRecoveryGeneration()
    if (this.current && !sameGeneration(token, this.current.token)) this.cancelCurrent()
    const snapshot = this.client.getSnapshot()
    const view = snapshot.state.threads[this.threadId]
    if (!token || this.current || (this.failedGeneration && sameGeneration(token, this.failedGeneration)) ||
      (this.completedGeneration && sameGeneration(token, this.completedGeneration)) ||
      this.store.hasCompleteRecoveredHistory(token) ||
      snapshot.connection !== 'open' || !view?.caughtUp || !view.cursor ||
      (view.nativeAgentsFrom === 1 && (view.nativeAgentsTruncated ?? 0) === 0)) return
    const current = { token, cancel: null as (() => void) | null }
    this.current = current
    void this.recover(current, view.lines, view.cursor.seq, view.nativeAgentsTruncated ?? 0)
  }

  private async recover(current: { token: RecoveryGeneration; cancel: (() => void) | null },
    loaded: readonly LogLine[], cursor: number, truncatedCount: number) {
    const entries = new Map<string, NativeAgentRecord>()
    const ends = new Map<string, number>()
    const consume = (lines: readonly LogLine[]) => {
      for (const line of lines) {
        if (line.type === 'run.finished') ends.set(line.runId, Math.max(ends.get(line.runId) ?? 0, line.seq))
        if (line.type !== 'item.completed' || !isKnownTurnItem(line.item)) continue
        const item = line.item
        if (item.type !== 'subagent' || item.origin !== 'provider_native' || item.threadId !== (threadKeyParts(this.threadId)?.threadId ?? this.threadId)) continue
        const key = JSON.stringify([item.driver, item.subagentId])
        const old = entries.get(key)
        const record: NativeAgentRecord = { epoch: current.token.epoch, nativeKey: key, itemId: item.id, parentItemId: item.parentItemId,
          firstItemId: item.id, runId: line.runId, ordinal: item.ordinal, driver: item.driver, subagentId: item.subagentId,
          childThreadId: item.childThreadId, status: item.status, title: item.title, task: item.prompt,
          provider: item.providerInstanceId, model: null, summary: item.result ?? item.progress ?? null,
          firstSeq: line.seq, lastSeq: line.seq, firstAt: timestamp(line.at), lastAt: timestamp(line.at) }
        if (!old) entries.set(key, record)
        else if (line.seq > old.lastSeq) entries.set(key, { ...record, firstSeq: old.firstSeq, firstAt: old.firstAt, firstItemId: old.firstItemId })
        else if (line.seq < old.firstSeq) entries.set(key, { ...old, firstSeq: line.seq, firstAt: record.firstAt, firstItemId: item.id })
      }
    }
    const publish = (complete: boolean) => {
      // A run can finish while an older page is in flight. Fold the latest live lines before publishing.
      consume(this.client.getSnapshot().state.threads[this.threadId]?.lines ?? [])
      const result = new Map<string, NativeAgentRecord>()
      for (const [key, record] of entries) {
        const interrupted = active(record.status) && record.runId && (ends.get(record.runId) ?? 0) > record.lastSeq
        result.set(key, interrupted ? { ...record, status: 'interrupted' } : record)
      }
      this.store.setRecoveredHistory({ epoch: current.token.epoch, entries: result, complete,
        truncatedCount: complete ? 0 : truncatedCount }, current.token)
      if (complete) this.completedGeneration = current.token
    }
    try {
      consume(loaded)
      let before = loaded.reduce((min, line) => Math.min(min, line.seq), cursor + 1)
      loaded = [] // Do not retain transcript lines while waiting for a page.
      while (before > 1) {
        if (this.current !== current || !sameGeneration(this.store.getRecoveryGeneration(), current.token)) return
        const request = this.client.readAgentHistoryPage(this.threadId, before, 256)
        current.cancel = request.cancel
        let timer: ReturnType<typeof setTimeout> | undefined
        const timeout = new Promise<never>((_, reject) => { timer = setTimeout(() => { request.cancel(); reject(new Error(webT("appError.agentHistoryTimeout"))) }, this.client.commandTimeoutMs) })
        let page
        try { page = await Promise.race([request.promise, timeout]) } finally { clearTimeout(timer); current.cancel = null }
        if (this.current !== current || !sameGeneration(this.store.getRecoveryGeneration(), current.token)) return
        if (page.threadId !== this.threadId) throw new Error('Agent history page belongs to another thread.')
        const older = page.lines.filter(line => line.seq < before)
        if (!older.length && page.hasMore) throw new Error('Agent history page did not advance.')
        consume(older)
        const next = older.length ? older.reduce((min, line) => Math.min(min, line.seq), before) : 1
        const complete = !page.hasMore || next <= 1
        publish(complete)
        if (complete) return
        before = next
      }
      if (this.current === current) publish(true)
    } catch (error) {
      if (this.current === current) {
        this.failedGeneration = current.token
        this.onError(error instanceof Error ? error : new Error(String(error)))
      }
    } finally {
      if (this.current === current) this.current = null
    }
  }
}
