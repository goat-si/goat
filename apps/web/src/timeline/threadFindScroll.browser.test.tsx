// Thread find (⌘F) in the real thread view (App + FakeHost, 1440x900) on a long thread whose older pages load while
// find is open and whose live run streams text at the end. Find keeps the reader's place: typing reveals the match
// and holds it in view while older pages arrive and text streams in, and closing find leaves the viewport where the
// reader was, instead of snapping to the live end.
import '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost } from '../host/fakeHost'
import { OWNER_LONG_THREAD, withOwnerLoad } from '../test/demoOwnerLoad'
import { wireFrames } from '../test/demoPerfSubagents'
import type { LogLine } from '../host/wire'
import { UiStore } from '../ui-state/uiState'
import { isMacPlatform } from '@goat2/client/runtime/shared/keybindings'
import { frames } from '../test/mainThreadProbe'
import { quiet, until } from '../test/ownerLoadProbe'

vi.setConfig({ testTimeout: 90_000 })
let cleanup: (() => Promise<void>) | undefined
afterEach(async () => { await cleanup?.(); cleanup = undefined })

const TURNS = 200
const distanceFromEnd = (s: HTMLElement) => s.scrollHeight - s.clientHeight - s.scrollTop

/** The fake host's log writer and frame sender, which the public FakeHost API keeps protected. */
interface FakeHostInternals {
  readonly world: { readonly threads: Record<string, { lines: LogLine[] }> }
  readonly threadSubs: ReadonlyMap<string, string>
  append(thread: unknown, event: unknown): void
  emit(frame: unknown): void
}

/**
 * Mounts the long thread with answers of very different heights (a code block of 2 to 91 lines), `markers` appended to
 * chosen turns' answers, and a live run that streams a word into a new answer every fourth frame.
 */
async function mountStreamingLongThread(markers: Readonly<Record<number, string>>) {
  await page.viewport(1440, 900)
  const world = withOwnerLoad(demoWorld(), { longTurns: TURNS })
  let turn = 0
  for (const line of world.threads[OWNER_LONG_THREAD]!.lines) {
    if (line.type !== 'item.completed') continue
    const message = line.item as { type: string; text?: string }
    if (message.type !== 'assistant_message') continue
    const code = Array.from({ length: 2 + ((turn * 37) % 90) }, (_, i) => 'log line ' + i + ' of the build output').join('\n')
    message.text += (markers[turn] ? '\n\n' + markers[turn] : '') + '\n\n```text\n' + code + '\n```\n'
    turn++
  }
  const fake = new FakeHost(world)
  const client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: OWNER_LONG_THREAD, sidebarOpen: true }, null)
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root: Root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await until(() => document.querySelectorAll('[data-timeline-row-id]').length >= 4)
  await quiet()
  const scroller = document.querySelector('.messages-timeline-scroll') as HTMLElement
  const internals = fake as unknown as FakeHostInternals
  internals.append(internals.world.threads[OWNER_LONG_THREAD], { type: 'run.started', runId: 'live-run', inputIds: [], generation: 1, engineRef: null })
  let streaming = true
  let frame = 0
  let offset = 0
  let word = 0
  // One streamed word every fourth frame (about 15 a second), for as long as the test runs.
  const stream = () => {
    if (!streaming) return
    requestAnimationFrame(stream)
    if (frame++ % 4 !== 0) return
    const subId = [...internals.threadSubs].find(([, threadId]) => threadId === OWNER_LONG_THREAD)?.[0]
    if (!subId) return
    const text = 'streamed word ' + word++ + (word % 8 === 0 ? '\n\n' : ' ')
    internals.emit({ type: 'text_append', subId, threadId: OWNER_LONG_THREAD, itemId: 'live-answer', offset, text, streamKind: 'assistant_text' })
    offset += text.length
  }
  stream()
  // Helper to observe when an explicit or on-demand older page request has landed.
  const olderPageLoaded = () => {
    const thread = client.getSnapshot().state.threads[OWNER_LONG_THREAD]
    return thread?.loadedOlder === true && thread.pageReqId === null
  }
  cleanup = async () => { streaming = false; await frames(2); root.unmount(); client.close(); host.remove() }
  await frames(10)
  return { client, scroller, olderPageLoaded }
}

async function openFind(scroller: HTMLElement, query: string) {
  scroller.focus()
  // Find is ⌘F on macOS and Ctrl+F elsewhere (the Linux CI browser), as the shortcut resolver reads the platform.
  await userEvent.keyboard(isMacPlatform(navigator.platform) ? '{Meta>}f{/Meta}' : '{Control>}f{/Control}')
  await until(() => document.querySelector('input[aria-label="Find in thread"]') !== null)
  await userEvent.fill(document.querySelector('input[aria-label="Find in thread"]') as HTMLInputElement, query)
}

const findLabel = () => document.querySelector('[data-thread-find-bar] [aria-hidden]')?.textContent ?? ''

/** The active match's top relative to the timeline viewport, or null while none is painted. */
function activeMatchTop(scroller: HTMLElement): number | null {
  const active = CSS.highlights.get('goat-thread-find-active')
  const range = active ? ([...active][0] as Range | undefined) : undefined
  if (!range) return null
  return range.getBoundingClientRect().top - scroller.getBoundingClientRect().top
}

function expectInView(scroller: HTMLElement, top: number | null) {
  expect(top).not.toBeNull()
  expect(top!).toBeGreaterThanOrEqual(0)
  expect(top!).toBeLessThan(scroller.clientHeight)
}

it('a match typed while older pages load is revealed and stays in view while text streams in', async () => {
  const { client, scroller, olderPageLoaded } = await mountStreamingLongThread({ [TURNS - 1]: 'needle at the end' })
  expect(distanceFromEnd(scroller)).toBeLessThanOrEqual(80)
  await openFind(scroller, 'needle')
  await until(() => findLabel() === '1/1' && activeMatchTop(scroller) !== null)
  expect(client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.loadedOlder).not.toBe(true)
  client.readOlder(OWNER_LONG_THREAD)
  await until(olderPageLoaded)
  await frames(20)
  expect(findLabel()).toBe('1/1')
  const settled = activeMatchTop(scroller)
  expectInView(scroller, settled)
  const scrollTop = scroller.scrollTop
  // Streaming at the end and the last page's layout must not move the reader: no jump, no drift.
  for (let i = 0; i < 60; i++) {
    await frames(1)
    expect(Math.abs(scroller.scrollTop - scrollTop)).toBeLessThanOrEqual(1)
    expect(Math.abs((activeMatchTop(scroller) ?? Number.NaN) - settled!)).toBeLessThanOrEqual(1)
  }
})

it('closing find after an older page landed leaves the reader where they were while text streams in', async () => {
  const { client, scroller, olderPageLoaded } = await mountStreamingLongThread({ [TURNS - 1]: 'needle at the end' })
  await openFind(scroller, 'needle')
  await until(() => findLabel() === '1/1' && activeMatchTop(scroller) !== null)
  client.readOlder(OWNER_LONG_THREAD)
  await until(olderPageLoaded)
  await frames(20)
  const reading = rowAtTop(scroller)
  await userEvent.keyboard('{Escape}')
  await until(() => document.querySelector('[data-thread-find-bar]') === null)
  for (let i = 0; i < 60; i++) {
    await frames(1)
    expect(Math.abs((rowTop(scroller, reading.id) ?? Number.NaN) - reading.top)).toBeLessThanOrEqual(2)
  }
})

it('closing find with the close button leaves the reader on the match they stepped to', async () => {
  const { scroller } = await mountStreamingLongThread({ [TURNS - 12]: 'needle in the middle', [TURNS - 1]: 'needle at the end' })
  await openFind(scroller, 'needle')
  await until(() => findLabel().endsWith('/2'))
  await frames(20)
  for (let i = 0; i < 3 && findLabel() !== '1/2'; i++) { await userEvent.keyboard('{Enter}'); await frames(20) }
  await until(() => findLabel() === '1/2' && activeMatchTop(scroller) !== null)
  expect(findLabel()).toBe('1/2')
  expectInView(scroller, activeMatchTop(scroller))
  expect(distanceFromEnd(scroller)).toBeGreaterThan(2000)
  const reading = rowAtTop(scroller)
  await userEvent.click(document.querySelector('button[aria-label="Close find"]') as HTMLButtonElement)
  await until(() => document.querySelector('[data-thread-find-bar]') === null)
  for (let i = 0; i < 60; i++) {
    await frames(1)
    expect(distanceFromEnd(scroller)).toBeGreaterThan(2000)
    expect(Math.abs((rowTop(scroller, reading.id) ?? Number.NaN) - reading.top)).toBeLessThanOrEqual(2)
  }
})

/** The timeline row at the top edge of the viewport, with its top relative to the viewport. */
function rowAtTop(scroller: HTMLElement): { id: string; top: number } {
  const view = scroller.getBoundingClientRect()
  let best: { id: string; top: number } | null = null
  for (const row of scroller.querySelectorAll<HTMLElement>('[data-timeline-row-id]')) {
    const box = row.getBoundingClientRect()
    if (box.height === 0 || box.bottom <= view.top || box.top >= view.bottom) continue
    if (best === null || box.top < best.top + view.top) best = { id: row.dataset.timelineRowId!, top: box.top - view.top }
  }
  if (best === null) throw new Error('no timeline row in the viewport')
  return best
}

function rowTop(scroller: HTMLElement, id: string): number | null {
  const row = scroller.querySelector<HTMLElement>('[data-timeline-row-id="' + CSS.escape(id) + '"]')
  return row ? row.getBoundingClientRect().top - scroller.getBoundingClientRect().top : null
}
