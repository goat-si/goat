// Loading older pages keeps the reader's place in the real thread view (App + FakeHost owner-load world, 1440x900).
// A thread that reads older pages as it opens (the requests dock and the Inbox decision detail do) still opens at the
// bottom; a reader at the bottom stays there with the same last message in view; a reader scrolled up keeps the
// message they were reading at the same height. The first case was red from 56e8b43092 (52rem reading width): the
// first page became short enough that the older page arrived before LegendList's opening scroll had laid out, the
// list then scrolled back to its stale end (2343 of 32792 px) and that move released follow.
import '../../../../test/reactRenderCounter'
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { V1I18n } from '@v1/surfaces'
import { App } from '../../../../App'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost } from '../../../../host/fakeHost'
import { OWNER_LONG_THREAD, withOwnerLoad } from '../../../../host/demoOwnerLoad'
import { wireFrames } from '../../../../host/demoPerfSubagents'
import { UiStore } from '../../../../ui-state/uiState'
import { frames } from '../perf/mainThreadProbe'
import { quiet, until } from '../perf/ownerLoadProbe'

vi.setConfig({ testTimeout: 60_000 })
let cleanup: (() => Promise<void>) | undefined
afterEach(async () => { await cleanup?.(); cleanup = undefined })

const distanceFromEnd = (s: HTMLElement) => s.scrollHeight - s.clientHeight - s.scrollTop

async function mountLongThread(opts: { settle: boolean }) {
  await page.viewport(1440, 900)
  const fake = new FakeHost(withOwnerLoad(demoWorld()))
  const client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: OWNER_LONG_THREAD, sidebarOpen: true }, null)
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root: Root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await until(() => document.querySelectorAll('[data-minimap-strip]').length >= 2)
  const scroller = document.querySelector('.messages-timeline-scroll') as HTMLElement
  // The timeline remembers each thread's position for the next mount; leave this one at the end.
  cleanup = async () => {
    scroller.scrollTop = scroller.scrollHeight; await frames(4); await quiet()
    root.unmount(); client.close(); host.remove()
  }
  if (opts.settle) await quiet()
  const readOlderPage = async () => {
    const thread = () => client.getSnapshot().state.threads[OWNER_LONG_THREAD]
    const had = thread()!.lines.length
    client.readOlder(OWNER_LONG_THREAD, 500)
    await until(() => (thread()?.lines.length ?? 0) > had && !thread()?.pageReqId)
    await frames(4)
    await quiet()
  }
  return { scroller, readOlderPage }
}

/** The visible timeline row nearest one edge of the viewport, with its distance from that edge in px. */
function rowAtEdge(scroller: HTMLElement, edge: 'top' | 'bottom') {
  const view = scroller.getBoundingClientRect()
  let best: { id: string; offset: number } | null = null
  for (const row of scroller.querySelectorAll<HTMLElement>('[data-timeline-row-id]')) {
    const box = row.getBoundingClientRect()
    if (box.height === 0 || box.bottom <= view.top || box.top >= view.bottom) continue
    const offset = edge === 'top' ? box.top - view.top : view.bottom - box.bottom
    if (best === null || offset < best.offset) best = { id: row.getAttribute('data-timeline-row-id') ?? '', offset }
  }
  if (best === null) throw new Error('no visible timeline row')
  return best
}
function offsetOf(scroller: HTMLElement, id: string, edge: 'top' | 'bottom') {
  const row = scroller.querySelector<HTMLElement>(`[data-timeline-row-id="${CSS.escape(id)}"]`)
  if (!row) return null
  const view = scroller.getBoundingClientRect(); const box = row.getBoundingClientRect()
  return edge === 'top' ? box.top - view.top : view.bottom - box.bottom
}

it('a thread that reads older pages as it opens still opens at the bottom', async () => {
  const { scroller, readOlderPage } = await mountLongThread({ settle: false })
  for (let n = 0; n < 3; n++) await readOlderPage()
  expect(distanceFromEnd(scroller)).toBeLessThanOrEqual(2)
  expect(document.querySelector<HTMLButtonElement>('[aria-label="Next turn"]')?.disabled).toBe(true)
})

it('a reader at the bottom stays at the bottom when older pages load', async () => {
  const { scroller, readOlderPage } = await mountLongThread({ settle: true })
  expect(distanceFromEnd(scroller)).toBeLessThanOrEqual(2)
  const last = rowAtEdge(scroller, 'bottom')
  for (let n = 0; n < 3; n++) await readOlderPage()
  expect(distanceFromEnd(scroller)).toBeLessThanOrEqual(2)
  const offset = offsetOf(scroller, last.id, 'bottom')
  expect(offset).not.toBeNull()
  expect(Math.abs(offset! - last.offset)).toBeLessThanOrEqual(2)
})

it('a reader scrolled up mid-thread keeps the message they read when an older page loads', async () => {
  const { scroller, readOlderPage } = await mountLongThread({ settle: true })
  await readOlderPage()
  for (let i = 0; i < 10; i++) { scroller.scrollTop -= 300; await frames(1) }
  await frames(4); await quiet()
  expect(distanceFromEnd(scroller)).toBeGreaterThan(1000)
  const reading = rowAtEdge(scroller, 'top')
  await readOlderPage()
  const offset = offsetOf(scroller, reading.id, 'top')
  expect(offset).not.toBeNull()
  expect(Math.abs(offset! - reading.offset)).toBeLessThanOrEqual(2)
})
