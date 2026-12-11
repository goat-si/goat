// Scrolling up toward the top of a thread loads its earlier turns by itself (App + FakeHost owner-load world, 1440x900).
// The page request is held or refused at the transport, so each case sees exactly what the timeline asked for: nothing
// while it opens at the bottom or the window resizes, one request however long the reader keeps scrolling while a page
// is on its way, the reader's row held still while that page lands under a streaming answer, and a failed page that waits
// for Retry instead of asking again.
import '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost, item } from '../host/fakeHost'
import { OWNER_LONG_THREAD, withOwnerLoad } from '../host/demoOwnerLoad'
import { wireFrames } from '../host/demoPerfSubagents'
import type { Transport } from '../host/transport'
import type { ClientFrame } from '../host/wire'
import { UiStore } from '../ui-state/uiState'
import { frames } from '../perf/mainThreadProbe'
import { quiet, until } from '../perf/ownerLoadProbe'

vi.setConfig({ testTimeout: 90_000 })
let cleanup: (() => Promise<void>) | undefined
afterEach(async () => { await cleanup?.(); cleanup = undefined })

type PageMode = 'pass' | 'hold' | 'fail'
type FakeInternals = { emit(frame: unknown): void; append(thread: unknown, event: unknown): void; world: { threads: Record<string, unknown> } }

async function mountLongThread() {
  await page.viewport(1440, 900)
  const fake = new FakeHost(withOwnerLoad(demoWorld()))
  const internals = fake as unknown as FakeInternals
  const wire = wireFrames(fake)
  const pages = { mode: 'pass' as PageMode, sent: 0, held: [] as ClientFrame[] }
  const transport = new Proxy(wire, {
    get(target, key) {
      if (key === 'send') {
        return (frame: ClientFrame) => {
          if (frame.type === 'read_page' && frame.threadId === OWNER_LONG_THREAD) {
            pages.sent++
            if (pages.mode === 'hold') { pages.held.push(frame); return }
            if (pages.mode === 'fail') {
              queueMicrotask(() => internals.emit({ type: 'error', reqId: frame.reqId, code: 'store_error', message: 'History unavailable' }))
              return
            }
          }
          target.send(frame)
        }
      }
      return Reflect.get(target, key, target) as unknown
    },
  }) as Transport
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: OWNER_LONG_THREAD, sidebarOpen: true }, null)
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root: Root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await until(() => document.querySelectorAll('[data-minimap-strip]').length >= 2)
  const scroller = document.querySelector('.messages-timeline-scroll') as HTMLElement
  cleanup = async () => {
    pages.mode = 'pass'
    for (const frame of pages.held.splice(0)) wire.send(frame)
    scroller.scrollTop = scroller.scrollHeight; await frames(4); await quiet()
    root.unmount(); client.close(); host.remove()
  }
  await quiet()
  const thread = () => client.getSnapshot().state.threads[OWNER_LONG_THREAD]!
  const releasePages = async () => {
    const had = thread().lines.length
    pages.mode = 'pass'
    for (const frame of pages.held.splice(0)) wire.send(frame)
    await until(() => thread().lines.length > had && !thread().pageReqId)
  }
  /** A run that streams an answer at the bottom of the thread, one chunk per frame, until stop(). */
  const streamAtBottom = () => {
    const subId = thread().subId!
    const fakeThread = internals.world.threads[OWNER_LONG_THREAD]
    const runId = 'auto-load-run'
    const itemId = 'auto-load-answer'
    const at = new Date().toISOString()
    internals.append(fakeThread, { type: 'run.started', runId, inputIds: [], generation: 1, engineRef: null })
    let offset = 0
    let running = true
    const chunk = 'The loader keeps every separator it reads, so the cache key stays stable across machines. '
    const done = (async () => {
      while (running) {
        const text = offset % 6 === 5 ? chunk + '\n\n' : chunk
        internals.emit({ type: 'text_append', subId, threadId: OWNER_LONG_THREAD, itemId, offset, text })
        offset += text.length
        await frames(1)
      }
    })()
    return {
      grew: () => offset,
      stop: async () => {
        running = false
        await done
        internals.append(fakeThread, { type: 'item.completed', runId, engineLocator: null, item: item(OWNER_LONG_THREAD, runId, itemId, at, { type: 'assistant_message', messageId: itemId, text: 'done', streaming: false }) })
        internals.append(fakeThread, { type: 'run.finished', runId, outcome: 'completed' })
      },
    }
  }
  return { scroller, pages, thread, releasePages, streamAtBottom }
}

/** The visible timeline row nearest the top of the viewport, with its distance from that edge in px. */
function rowAtTop(scroller: HTMLElement) {
  const view = scroller.getBoundingClientRect()
  let best: { id: string; offset: number } | null = null
  for (const row of scroller.querySelectorAll<HTMLElement>('[data-timeline-row-id]')) {
    const box = row.getBoundingClientRect()
    if (box.height === 0 || box.bottom <= view.top + 40 || box.top >= view.bottom) continue
    const offset = box.top - view.top
    if (best === null || Math.abs(offset) < Math.abs(best.offset)) best = { id: row.getAttribute('data-timeline-row-id') ?? '', offset }
  }
  if (best === null) throw new Error('no visible timeline row')
  return best
}
function offsetOf(scroller: HTMLElement, id: string) {
  const row = scroller.querySelector<HTMLElement>(`[data-timeline-row-id="${CSS.escape(id)}"]`)
  if (!row) return null
  return row.getBoundingClientRect().top - scroller.getBoundingClientRect().top
}

/** Scrolls up the way a reader does: one step per frame, each step reported by its own scroll event. */
async function scrollUpTo(scroller: HTMLElement, target: number, step = 400) {
  while (scroller.scrollTop > target) {
    scroller.scrollTop = Math.max(target, scroller.scrollTop - step)
    await frames(1)
  }
  await frames(2)
}
const wheelUp = (scroller: HTMLElement) =>
  scroller.dispatchEvent(new WheelEvent('wheel', { deltaY: -120, bubbles: true, cancelable: true }))
const loadingRow = () => document.querySelector('[data-timeline-history="loading"]')
const retryButton = () => document.querySelector<HTMLButtonElement>('[data-timeline-history="error"] button')

it('opening a long thread at the bottom, and resizing it there, loads no earlier turns', async () => {
  const { scroller, pages } = await mountLongThread()
  expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(2)
  await page.viewport(1440, 520); await frames(6); await quiet()
  await page.viewport(1440, 900); await frames(6); await quiet()
  expect(pages.sent).toBe(0)
})

it('scrolling up toward the top asks for earlier turns once while that page is on its way', async () => {
  const { scroller, pages, releasePages } = await mountLongThread()
  pages.mode = 'hold'
  await scrollUpTo(scroller, 3000, 3000)
  await quiet()
  expect(pages.sent).toBe(0)
  await scrollUpTo(scroller, 0)
  for (let n = 0; n < 8; n++) { wheelUp(scroller); scroller.scrollTop = Math.max(0, scroller.scrollTop - 50); await frames(1) }
  await frames(4)
  expect(pages.sent).toBe(1)
  expect(loadingRow()).not.toBeNull()
  await releasePages()
  await frames(4); await quiet()
  expect(pages.sent).toBe(1)
  expect(loadingRow()).toBeNull()
  // The page landed above the reader; scrolling on up toward the new top asks for the next one.
  pages.mode = 'hold'
  await scrollUpTo(scroller, 0)
  expect(pages.sent).toBe(2)
})

for (const streaming of [false, true]) {
  it(`the row being read stays where it is while earlier turns land above it${streaming ? ' and an answer streams below' : ''}`, async () => {
    const { scroller, pages, releasePages, streamAtBottom } = await mountLongThread()
    pages.mode = 'hold'
    await scrollUpTo(scroller, 3000, 3000)
    await quiet()
    await scrollUpTo(scroller, 300)
    expect(pages.sent).toBe(1)
    await quiet()
    const stream = streaming ? streamAtBottom() : null
    if (stream) { await frames(10); expect(stream.grew()).toBeGreaterThan(0) }
    const reading = rowAtTop(scroller)
    const heightBefore = scroller.scrollHeight
    const release = releasePages()
    const drift: number[] = []
    for (let n = 0; n < 45; n++) {
      await frames(1)
      const offset = offsetOf(scroller, reading.id)
      drift.push(offset === null ? Number.POSITIVE_INFINITY : Math.abs(offset - reading.offset))
    }
    await release
    await stream?.stop()
    await frames(4); await quiet()
    expect(scroller.scrollHeight).toBeGreaterThan(heightBefore)
    const settled = offsetOf(scroller, reading.id)
    drift.push(settled === null ? Number.POSITIVE_INFINITY : Math.abs(settled - reading.offset))
    expect(Math.max(...drift), `per-frame drift of the row being read: ${drift.map((d) => d.toFixed(1)).join(' ')}`).toBeLessThanOrEqual(2)
  })
}

it('a failed page waits for Retry instead of asking again', async () => {
  const { scroller, pages, thread } = await mountLongThread()
  pages.mode = 'fail'
  await scrollUpTo(scroller, 3000, 3000)
  await quiet()
  await scrollUpTo(scroller, 0)
  await until(() => thread().pageError !== null && retryButton() !== null)
  for (let n = 0; n < 20; n++) { wheelUp(scroller); scroller.scrollTop = 400 - (n % 4) * 100; await frames(1) }
  await quiet()
  expect(pages.sent).toBe(1)
  expect(document.querySelector('[data-timeline-history="error"]')?.textContent).toContain('History unavailable')
  pages.mode = 'hold'
  retryButton()!.click()
  await frames(4)
  expect(pages.sent).toBe(2)
  expect(retryButton()).toBeNull()
  expect(loadingRow()).not.toBeNull()
})

