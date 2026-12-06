// Q21: production browser probe using the mobile lane's synthetic coordinator log and live script.
// Run each phase on a fresh client/storage. Timings are observations, not performance budgets.
import { readRenderCounts, resetRenderCounts, topRenders } from '../../../../test/reactRenderCounter'
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { V1I18n } from '@v1/surfaces'
import { App } from '../../../../App'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient, localStorageCache } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import type { Transport } from '../../../../host/transport'
import type { HostFrame, LogLine, TurnItem } from '../../../../host/wire'
import { UiStore } from '../../../../ui-state/uiState'
import { buildLiveStreamingScript, makeLongThreadHostDouble, type LiveStreamingStep } from '../../../../../../../packages/v1/client-runtime/src/goat2/testing/longThreadFixture'
import { delta, quiet, rendererMetrics, until } from './ownerLoadProbe'
import { frames, longTaskRecorder, startProfile } from './mainThreadProbe'

vi.setConfig({ testTimeout: 180_000 })

// Synthetic mobile fixture predates the required web item fields. Adapt only these fields to the
// goat2 turn_item and v1 OrchestrationV2 contracts; retain every frame, line, item and text.
function wireItem(item: TurnItem, live: boolean): TurnItem {
  if (item.type === 'user_message' && (item.inputIntent as string) === 'message') return { ...item, inputIntent: 'turn_start' }
  if (item.type === 'reasoning' && item.streaming === undefined) return { ...item, streaming: false }
  if (item.type === 'assistant_message' && item.streaming === undefined) return { ...item, streaming: live }
  return item
}
function wireLine(line: LogLine): LogLine {
  return line.type === 'item.completed' ? { ...line, item: wireItem(line.item, false) } : line
}
function wireFrame(frame: HostFrame): HostFrame {
  if (frame.type === 'thread_event') return { ...frame, line: wireLine(frame.line) }
  if (frame.type === 'thread_event_batch' || frame.type === 'page') return { ...frame, lines: frame.lines.map(wireLine) }
  if (frame.type === 'item_started') return { ...frame, item: wireItem(frame.item, true) }
  return frame
}

const finalTail = 'Next step: isolate each bottleneck into a measured slice'
function tailInScrollViewport(threadId: string): boolean {
  const timeline = document.querySelector<HTMLElement>(`[data-timeline="${threadId}"]`)
  const scroller = timeline?.querySelector<HTMLElement>('.messages-timeline-scroll')
  if (!timeline || !scroller || !timeline.textContent?.includes(finalTail)) return false
  const walker = document.createTreeWalker(timeline, NodeFilter.SHOW_TEXT)
  let node: Node | null
  while ((node = walker.nextNode())) {
    if (!node.textContent?.includes(finalTail)) continue
    const rect = node.parentElement?.getBoundingClientRect()
    const bounds = scroller.getBoundingClientRect()
    return !!rect && rect.width > 0 && rect.height > 0 && rect.bottom > Math.max(0, bounds.top) && rect.top < Math.min(innerHeight, bounds.bottom) && rect.right > Math.max(0, bounds.left) && rect.left < Math.min(innerWidth, bounds.right)
  }
  return false
}

it('measures card-only, full stream, and idle against the same coordinator history', async () => {
  await page.viewport(1440, 900)
  for (const phase of ['cards', 'stream', 'idle', 'correctness'] as const) {
    const fixture = makeLongThreadHostDouble({ totalTurns: 120, childCount: 20, toolsPerTurn: 3, honorCompactWindow: false })
    const script = buildLiveStreamingScript(fixture.log)
    expect(fixture.log.lines).toHaveLength(1213)
    expect(fixture.log.totalItems).toBe(720)
    const count = (kind: LiveStreamingStep['kind']) => script.filter((step) => step.kind === kind).length
    expect(Object.fromEntries(['thread_event', 'own_card_changed', 'item_started', 'text_append', 'child_card_changed', 'thread_usage'].map((kind) => [kind, count(kind as LiveStreamingStep['kind'])]))).toEqual({ thread_event: 20, own_card_changed: 20, item_started: 16, text_append: 113, child_card_changed: 19, thread_usage: 3 })
    expect(script.filter((s) => s.kind === 'text_append' && s.frame.streamKind === 'assistant_text')).toHaveLength(98)
    expect(script.filter((s) => s.kind === 'text_append' && s.frame.streamKind === 'command_output')).toHaveLength(15)
    expect(new Set(script.filter((s) => s.kind === 'child_card_changed').map((s) => (s.frame.card as { id: string }).id)).size).toBe(8)
    const socket = fixture.host.socket
    const listeners = new Set<(frame: HostFrame) => void>()
    const replayPrefixed = new Set<string>()
    const onMessage = (event: { data?: unknown }) => {
      if (typeof event.data !== 'string') throw new Error('fixture sent a non-JSON frame')
      let frame = JSON.parse(event.data) as HostFrame
      // The mobile fixture starts at run.started. The web host starts replay at a checkpoint;
      // prepend the actual contiguous fixture lines from the preceding checkpoint so paging is enabled.
      if (frame.type === 'thread_event_batch' && frame.lines.length > 0 && !replayPrefixed.has(frame.subId)) {
        replayPrefixed.add(frame.subId)
        const first = frame.lines[0]!.seq
        const checkpoint = fixture.log.lines.findLast((line) => line.type === 'checkpoint' && line.seq < first)
        if (!checkpoint) throw new Error('fixture replay has no preceding checkpoint')
        const prefix = JSON.parse(JSON.stringify(fixture.log.lines.filter((line) => line.seq >= checkpoint.seq && line.seq < first))) as typeof frame.lines
        frame = { ...frame, lines: [...prefix, ...frame.lines] }
      }
      frame = wireFrame(frame)
      for (const listener of listeners) listener(frame)
    }
    socket.addEventListener('message', onMessage)
    const transport: Transport = {
      state: 'open',
      // WebSocket replies arrive after the sender has installed its subscription state.
      send: (frame) => {
        // The fixture serves only the coordinator; child cards have no synthetic transcript.
        if (frame.type === 'subscribe_thread' && frame.threadId !== fixture.log.threadId) return
        queueMicrotask(() => socket.send(JSON.stringify(frame)))
      },
      onFrame: (cb) => { listeners.add(cb); return () => { listeners.delete(cb) } },
      onState: () => () => {},
      close: () => { socket.removeEventListener('message', onMessage); socket.close() },
    }
    const key = 'q21-coordinator-perf-' + phase
    localStorage.removeItem(key)
    localStorage.removeItem(key + '.refused')
    const realCache = localStorageCache(key)
    let saveRequests = 0
    let cachePagehide: EventListenerOrEventListenerObject | null = null
    const cache = { ...realCache, save(snapshot: Parameters<typeof realCache.save>[0]) {
      saveRequests++
      const listenerSpy = vi.spyOn(window, 'addEventListener')
      try {
        realCache.save(snapshot)
        const added = listenerSpy.mock.calls.find((args) => args[0] === 'pagehide')
        if (added) cachePagehide = added[1] as EventListenerOrEventListenerObject
      } finally { listenerSpy.mockRestore() }
    } }
    const client = new HostClient(transport, { outbox: memoryStorage(), cache, demo: 'integration' })
    const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
    const root = createRoot(host)
    const ui = new UiStore({ mode: 'threads', threadId: fixture.log.threadId, sidebarOpen: true }, null)
    let tasks: ReturnType<typeof longTaskRecorder> | null = null
    let profile: Awaited<ReturnType<typeof startProfile>> | null = null
    try {
      root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
      try {
        await until(() => fixture.getSubIds().threadSubId !== null && (client.getSnapshot().state.threads[fixture.log.threadId]?.lines.at(-1)?.seq ?? 0) === fixture.log.lastSeq, 8000)
      } catch (error) {
        const t = client.getSnapshot().state.threads[fixture.log.threadId]
        console.log('Q21 INIT ' + JSON.stringify({ phase, threadSubscription: fixture.getSubIds().threadSubId !== null, cardsSubscription: fixture.getSubIds().cardsSubId !== null, lines: t?.lines.length ?? 0, firstSeq: t?.lines[0]?.seq ?? 0, lastSeq: t?.lines.at(-1)?.seq ?? 0, expectedSeq: fixture.log.lastSeq, caughtUp: t?.caughtUp, cursorSeq: t?.cursor?.seq, cards: Object.keys(client.getSnapshot().state.cards).length }))
        throw error
      }
      while ((client.getSnapshot().state.threads[fixture.log.threadId]?.lines[0]?.seq ?? 1) > 1) {
        const before = client.getSnapshot().state.threads[fixture.log.threadId]!.lines[0]!.seq
        client.readOlder(fixture.log.threadId, 256)
        try { await until(() => (client.getSnapshot().state.threads[fixture.log.threadId]?.lines[0]?.seq ?? before) < before, 8000) }
        catch (error) {
          const t = client.getSnapshot().state.threads[fixture.log.threadId]
          console.log('Q21 PAGE ' + JSON.stringify({ phase, before, firstSeq: t?.lines[0]?.seq, lines: t?.lines.length, hasOlder: t?.hasOlder, pagePending: !!t?.pageReqId, pageError: t?.pageError }))
          throw error
        }
      }
      expect(client.getSnapshot().state.threads[fixture.log.threadId]?.lines.map((l) => l.seq)).toEqual(fixture.log.lines.map((l) => l.seq))
      await until(() => (document.querySelector(`[data-timeline="${fixture.log.threadId}"]`)?.textContent ?? '').includes('Turn 120 summary'))
      await quiet(500)
      // Prepending 1,213 historical lines via readOlder can leave LegendList slightly off-bottom
      // under CI runner contention; re-anchor at the end before starting the live stream.
      const preStreamScroller = document.querySelector<HTMLElement>(`[data-timeline="${fixture.log.threadId}"] .messages-timeline-scroll`)
      if (preStreamScroller && preStreamScroller.scrollHeight - preStreamScroller.clientHeight - preStreamScroller.scrollTop > 40) {
        const toEndBtn = document.querySelector<HTMLButtonElement>('button[data-scroll-to-end]')
        if (toEndBtn) toEndBtn.click()
        else {
          preStreamScroller.scrollTop = preStreamScroller.scrollHeight
          preStreamScroller.dispatchEvent(new Event('scroll', { bubbles: true }))
        }
        await until(() => preStreamScroller.scrollHeight - preStreamScroller.clientHeight - preStreamScroller.scrollTop <= 40, 8000)
        await quiet(300)
      }
      expect(document.querySelector('[data-v1-undecodable]')).toBeNull()
      // Invoke only this cache's real pagehide flush (not the page event), cancelling its pending timer.
      expect(cachePagehide, 'cache must register its flush listener').not.toBeNull()
      if (typeof cachePagehide === 'function') (cachePagehide as EventListener)(new Event('pagehide'))
      else (cachePagehide as EventListenerObject).handleEvent(new Event('pagehide'))
      expect(localStorage.getItem(key), 'initial cache flush must write').not.toBeNull()
      const initialSaves = saveRequests
      resetRenderCounts()
      const before = await rendererMetrics()
      if (phase !== 'correctness') {
        tasks = longTaskRecorder()
        profile = await startProfile(500, /remark|mdast|micromark|unified|Schema/i)
      }
      const selected = phase === 'stream' || phase === 'correctness' ? script : phase === 'cards' ? script.filter((s) => s.kind === 'own_card_changed' || s.kind === 'child_card_changed') : []
      const duration = Math.max(...script.map((s) => s.atMs))
      const counts: Record<string, number> = {}
      let maxLateMs = 0
      const start = performance.now()
      let tailBeforeCompletion: boolean | null = null
      for (const step of selected) {
        const delay = start + step.atMs - performance.now()
        if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay))
        maxLateMs = Math.max(maxLateMs, performance.now() - start - step.atMs)
        const line = step.kind === 'thread_event' ? step.frame.line as LogLine : null
        if (line?.type === 'item.completed' && line.item.type === 'assistant_message') {
          tailBeforeCompletion = (document.querySelector(`[data-timeline="${fixture.log.threadId}"]`)?.textContent ?? '').includes(finalTail)
          if (phase === 'correctness') {
            // This separate proof deliberately holds completion; it is not a pacing measurement.
            await frames(2)
            try { await until(() => tailInScrollViewport(fixture.log.threadId), 8000) }
            catch (error) {
              const tl = document.querySelector<HTMLElement>(`[data-timeline="${fixture.log.threadId}"]`)
              const sc = tl?.querySelector<HTMLElement>('.messages-timeline-scroll')
              console.log('Q21 TAIL ' + JSON.stringify({
                hasTailText: tl?.textContent?.includes(finalTail) ?? false,
                scrollTop: sc?.scrollTop,
                scrollHeight: sc?.scrollHeight,
                clientHeight: sc?.clientHeight,
                hasScrollToEndBtn: !!document.querySelector('button[data-scroll-to-end]'),
              }))
              throw error
            }
            expect(client.getSnapshot().state.threads[fixture.log.threadId]?.lines.some((l) => l.seq === line.seq)).toBe(false)
          }
        }
        if (!fixture.pushStep(step as LiveStreamingStep)) throw new Error('subscription missing for ' + step.kind)
        counts[step.kind] = (counts[step.kind] ?? 0) + 1
      }
      if (phase === 'idle') await new Promise((resolve) => setTimeout(resolve, duration))
      const deliveredMs = performance.now() - start
      if (phase === 'stream' || phase === 'correctness') {
        const finalSeq = fixture.log.lastSeq + script.filter((s) => s.kind === 'thread_event').length
        await until(() => client.getSnapshot().state.threads[fixture.log.threadId]?.lines.at(-1)?.seq === finalSeq)
        const liveLines = client.getSnapshot().state.threads[fixture.log.threadId]!.lines.filter((l) => l.seq > fixture.log.lastSeq)
        expect(liveLines.map((l) => l.seq)).toEqual(Array.from({ length: finalSeq - fixture.log.lastSeq }, (_, i) => fixture.log.lastSeq + i + 1))
        expect(liveLines.at(-1)?.type).toBe('run.finished')
        const completed = liveLines.find((l) => l.type === 'item.completed' && l.item.type === 'assistant_message')
        const expectedLine = script.find((step) => step.kind === 'thread_event' && (step.frame.line as LogLine).type === 'item.completed' && ((step.frame.line as Extract<LogLine, { type: 'item.completed' }>).item.type === 'assistant_message'))?.frame.line as Extract<LogLine, { type: 'item.completed' }> | undefined
        expect(expectedLine?.item.type).toBe('assistant_message')
        expect(completed?.type === 'item.completed' && completed.item.type === 'assistant_message' ? completed.item.text : null).toBe(expectedLine?.item.type === 'assistant_message' ? expectedLine.item.text : undefined)
        await until(() => (document.querySelector(`[data-timeline="${fixture.log.threadId}"]`)?.textContent ?? '').includes(finalTail), 8000)
      }
      await frames(4)
      await quiet(2500)
      expect(document.querySelector('[data-v1-undecodable]')).toBeNull()
      const elapsed = performance.now() - start
      const after = await rendererMetrics()
      const renders = readRenderCounts()
      const longTasks = tasks?.stop().summary ?? null; tasks = null
      const profileResult = profile ? await profile.stop() : null; profile = null
      console.log('Q21 COORDINATOR ' + JSON.stringify({ phase, historicalLines: fixture.log.lines.length, historicalItems: fixture.log.totalItems, scriptCounts: Object.fromEntries([...new Set(script.map((s) => s.kind))].map((k) => [k, script.filter((s) => s.kind === k).length])), delivered: counts, scheduledMs: duration, deliveredMs: Math.round(deliveredMs), tailBeforeCompletion, observationMs: Math.round(elapsed), quietWindowMs: 2500, maxLateMs: Math.round(maxLateMs), cacheSaveRequests: saveRequests - initialSaves, cacheWrites: null, commits: renders.commits, renders: renders.total, ...delta(before, after), longTasks, profile: profileResult, cachedBytes: localStorage.getItem(key)?.length ?? 0 }) + ' | ' + topRenders(renders, 15))
      expect(localStorage.getItem(key)).not.toBeNull()
      expect(counts).toEqual(selected.reduce<Record<string, number>>((result, step) => { result[step.kind] = (result[step.kind] ?? 0) + 1; return result }, {}))
    } finally {
      try { if (profile) await profile.stop() }
      finally {
        tasks?.stop()
        root.unmount(); client.close(); realCache.clear?.()
        if (cachePagehide) window.removeEventListener('pagehide', cachePagehide)
        host.remove(); localStorage.removeItem(key); localStorage.removeItem(key + '.refused')
      }
    }
  }
})
