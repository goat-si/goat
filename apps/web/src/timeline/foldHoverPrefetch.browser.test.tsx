// P14-2: the "Worked for" header of a turn the host's replay folded (subscribe_thread foldSettledTurns) loads that
// turn's work once the pointer, or keyboard focus, rests on it for 120 ms, so the click opens it with no round trip.
// Real thread view (App + FakeHost + HostClient, 1440x900 Chromium); the read_page frames the client sends are what
// is counted. A pointer that leaves before 120 ms, Save-Data, a cellular or 3G link, a turn already loading or loaded,
// and an unmount before the delay load nothing.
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
import { OWNER_LONG_THREAD, withOwnerLoad } from '../host/demoOwnerLoad'
import { wireFrames } from '../host/demoPerfSubagents'
import type { Transport } from '../host/transport'
import { UiStore } from '../ui-state/uiState'
import { frames } from '../perf/mainThreadProbe'
import { quiet, until } from '../perf/ownerLoadProbe'
import { HOVER_PREFETCH_DELAY_MS } from '../lib/hoverPrefetch'

vi.setConfig({ testTimeout: 90_000 })

type Sent = { readonly frame: Parameters<Transport['send']>[0]; readonly at: number }
let unmount: (() => void) | undefined
afterEach(() => { unmount?.(); unmount = undefined; Reflect.deleteProperty(navigator, 'connection') })
/**
 * The window a hover load must not happen in: twice the hover delay, armed after the hover itself (so after the hover's
 * own timer), so a load it allowed would have been sent before this resolves. Proves an absence: nothing to wait for.
 */
const noLoadWindow = () => new Promise((resolve) => setTimeout(resolve, HOVER_PREFETCH_DELAY_MS * 2)) // discipline-allow: test-fixed-sleep a negative check outlasting the 120 ms hover timer it races

async function mountLongThread() {
  await page.viewport(1440, 900)
  // The pointer rests where the last test left it; a header rendered under it would count as a hover. Park it in
  // the top-left corner (the sidebar's header) first.
  const corner = document.createElement('div'); corner.style.cssText = 'position:fixed;left:0;top:0;width:4px;height:4px;z-index:2147483647'
  document.body.append(corner)
  await userEvent.hover(corner)
  corner.remove()
  const fake = new FakeHost(withOwnerLoad(demoWorld(), { longTurns: 12, running: false }))
  const sent: Sent[] = []
  let failReadPages = false
  const emit = (frame: unknown) => (fake as unknown as { emit(frame: unknown): void }).emit(frame)
  const wire = wireFrames(fake)
  const transport = new Proxy(wire, {
    get(target, key) {
      if (key === 'send') {
        return (frame: Sent['frame']) => {
          sent.push({ frame, at: performance.now() })
          // A host that cannot read the page answers with an error for its reqId.
          if (failReadPages && frame.type === 'read_page') queueMicrotask(() => emit({ type: 'error', reqId: frame.reqId, code: 'store_error', message: 'store unavailable' }))
          else target.send(frame)
        }
      }
      return Reflect.get(target, key) as unknown
    },
  })
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: OWNER_LONG_THREAD, sidebarOpen: true }, null)
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root: Root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  let mounted = true
  unmount = () => { if (mounted) root.unmount(); mounted = false; client.close(); host.remove() }
  const folded = () => client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.foldedTurns ?? []
  await until(() => folded().length > 0 && document.querySelector('[data-timeline-row-kind="turn-fold"] button[aria-expanded="false"]') !== null)
  await quiet()
  /** The newest folded turn: its header and the read_page frames that load its work. */
  const target = () => {
    const digest = folded().at(-1)
    if (!digest) throw new Error('no folded turn')
    const row = document.querySelector('[data-timeline-row-id="turn-fold:' + digest.runId + '"]')
    const button = row?.querySelector('button[aria-expanded]')
    if (!(button instanceof HTMLButtonElement)) throw new Error('no fold header for ' + digest.runId)
    return { digest, button }
  }
  const { digest, button } = target()
  button.scrollIntoView({ block: 'center' })
  await quiet()
  const turn = Number(digest.runId.split('-run-').at(-1))
  const foldPages = () => sent.filter((s) => s.frame.type === 'read_page' && s.frame.before === digest.toSeq + 1)
  const isFolded = () => folded().some((d) => d.runId === digest.runId)
  const timelineText = () => document.querySelector('[data-timeline="' + OWNER_LONG_THREAD + '"]')?.textContent ?? ''
  // Nothing loaded the turn while the thread opened.
  expect(foldPages()).toHaveLength(0)
  return {
    client, sent, button, digest, foldPages, isFolded, timelineText,
    command: 'src/cache/key' + (turn % 40) + '.test.ts',
    unmountNow: () => { root.unmount(); mounted = false },
    failReadPages: (fail: boolean) => { failReadPages = fail },
  }
}

/**
 * A mouse arriving on (`pointerover`) or leaving (`pointerout`) the header, dispatched directly so two of them happen
 * in one task: React derives its onPointerEnter/onPointerLeave from these (EnterLeaveEventPlugin).
 */
function pointer(type: 'pointerover' | 'pointerout', target: Element) {
  target.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerType: 'mouse', pointerId: 1, isPrimary: true, relatedTarget: document.body }))
}

it('a pointer that leaves before 120 ms loads nothing; one that stays does', async () => {
  const t = await mountLongThread()
  pointer('pointerover', t.button)
  pointer('pointerout', t.button)
  await noLoadWindow()
  expect(t.foldPages()).toHaveLength(0)
  expect(t.isFolded()).toBe(true)
  // The same dispatched pointer, staying: the hover intent is armed by these events.
  pointer('pointerover', t.button)
  await until(() => t.foldPages().length === 1, 5_000)
})

it('120 ms of hover loads the folded turn once, keeps it closed, and the click opens it with no round trip', async () => {
  const t = await mountLongThread()
  let entered = 0
  t.button.addEventListener('pointerenter', () => { entered = performance.now() }, { capture: true })
  const top = t.button.getBoundingClientRect().top
  expect(t.timelineText()).not.toContain(t.command)
  await userEvent.hover(t.button)
  await until(() => t.foldPages().length > 0, 5_000)
  const waited = (t.foldPages()[0]?.at ?? 0) - entered
  // Never before the 120 ms rest (timers do not fire early); the upper bound only allows for a loaded machine.
  expect(waited).toBeGreaterThanOrEqual(119)
  expect(waited).toBeLessThan(1_500)
  await until(() => !t.isFolded(), 5_000)
  await quiet()
  // Loaded in the background: the row stays closed, in place, without a skeleton.
  expect(t.button.getAttribute('aria-expanded')).toBe('false')
  expect(t.button.getAttribute('aria-busy')).toBe('false')
  expect(Math.abs(t.button.getBoundingClientRect().top - top)).toBeLessThanOrEqual(1)
  expect(t.timelineText()).not.toContain(t.command)
  // Hovering again (the turn is loaded now) sends nothing more.
  await userEvent.unhover(t.button)
  await userEvent.hover(t.button)
  await noLoadWindow()
  expect(t.foldPages()).toHaveLength(1)
  const sentBeforeClick = t.sent.filter((s) => s.frame.type === 'read_page').length
  await userEvent.click(t.button)
  await frames(2)
  expect(t.button.getAttribute('aria-expanded')).toBe('true')
  expect(t.timelineText()).toContain(t.command)
  expect(t.button.getAttribute('aria-busy')).toBe('false')
  expect(t.sent.filter((s) => s.frame.type === 'read_page')).toHaveLength(sentBeforeClick)
})

it('Save-Data, a cellular link and 3G skip the hover load; a fast link does it', async () => {
  const t = await mountLongThread()
  for (const connection of [{ saveData: true, effectiveType: '4g' }, { type: 'cellular', effectiveType: '4g' }, { effectiveType: '3g' }]) {
    Object.defineProperty(navigator, 'connection', { configurable: true, get: () => connection })
    await userEvent.hover(t.button)
    await noLoadWindow()
    await userEvent.unhover(t.button)
    expect(t.foldPages(), JSON.stringify(connection)).toHaveLength(0)
    expect(t.isFolded()).toBe(true)
  }
  Object.defineProperty(navigator, 'connection', { configurable: true, get: () => ({ saveData: false, effectiveType: '4g', type: 'wifi' }) })
  await userEvent.hover(t.button)
  await until(() => t.foldPages().length === 1, 5_000)
})

it('an unmount before 120 ms leaves no timer behind', async () => {
  const t = await mountLongThread()
  pointer('pointerover', t.button)
  t.unmountNow()
  await noLoadWindow()
  expect(t.foldPages()).toHaveLength(0)
})

it('keyboard focus resting on the header loads it too', async () => {
  const t = await mountLongThread()
  await userEvent.keyboard('{Shift}')
  t.button.focus()
  expect(t.button.matches(':focus-visible')).toBe(true)
  await until(() => t.foldPages().length === 1, 5_000)
  await until(() => !t.isFolded(), 5_000)
  expect(t.button.getAttribute('aria-expanded')).toBe('false')
})

it('a failed hover load stays quiet on the closed row, and one click opens the turn and retries', async () => {
  const t = await mountLongThread()
  const label = t.button.textContent
  t.failReadPages(true)
  await userEvent.hover(t.button)
  await until(() => t.client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.foldPages?.[t.digest.runId]?.error != null, 5_000)
  expect(t.foldPages()).toHaveLength(1)
  // Nothing the reader asked for failed: the closed header reads as before.
  expect(t.button.textContent).toBe(label)
  expect(t.button.getAttribute('aria-expanded')).toBe('false')
  // A failed turn is not loaded again on hover; the click retries it.
  await userEvent.unhover(t.button)
  await userEvent.hover(t.button)
  await noLoadWindow()
  expect(t.foldPages()).toHaveLength(1)
  // Opened while the host still fails: the error shows on the open row.
  await userEvent.click(t.button)
  await until(() => t.foldPages().length === 2, 5_000)
  expect(t.button.getAttribute('aria-expanded')).toBe('true')
  await until(() => (t.button.textContent ?? '').includes("Couldn't load work"), 5_000)
  // Clicking the open, failed row retries in place.
  t.failReadPages(false)
  await userEvent.click(t.button)
  await until(() => t.foldPages().length === 3, 5_000)
  expect(t.button.getAttribute('aria-expanded')).toBe('true')
  await until(() => t.timelineText().includes(t.command), 5_000)
})
