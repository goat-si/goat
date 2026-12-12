// PERF-P0-05 (docs/lanes/goat2_perf_renderer.md): React render counts on the threads screen at the profiled load (PRD
// Part 11: 140 thread cards, 11 running). Counted per component by the DevTools-style commit hook, which must load
// before react-dom.
import { readRenderCounts, resetRenderCounts, setRenderDiagnosis, topRenders, type RenderCounts } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost } from '../host/fakeHost'
import { PERF_RUNNING_CARDS, PERF_TOTAL_CARDS, perfLaunchedId, withPerfThreads } from '../host/demoPerfThreads'
import { UiStore } from '../ui-state/uiState'
import { preloadWorkspaceRoutes } from '../app/workspaceRoutes'

const frames = (n: number) => new Promise<void>((resolve) => { const step = (k: number) => k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1)); step(n) })
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms))
/** Waits until React has made no commit for ms (a clock ticking every second would never let it; none runs here). */
async function quiet(ms = 400, limit = 15000) {
  const start = performance.now()
  let last = readRenderCounts().commits
  let since = performance.now()
  while (performance.now() - start < limit) {
    await new Promise((r) => setTimeout(r, 50))
    const now = readRenderCounts().commits
    if (now !== last) { last = now; since = performance.now() } else if (performance.now() - since >= ms) return
  }
  throw new Error('React did not go quiet')
}

/**
 * Keeps the real pointer parked off the sidebar and waits until no tooltip is open: an open row tooltip re-registers its
 * trigger when that row re-renders (CI run 47666597124: "c2 TooltipRoot: store#45=2"; a real hover on a row before the
 * change gave 15 commits). beforeAll parks it once; every measurement re-checks.
 */
async function parkPointer() {
  await userEvent.hover(page.getByTestId('pointer-away'))
  await vi.waitFor(() => expect(document.querySelector('[data-popup-open]')).toBeNull(), { timeout: 5000 })
}

// The app's minute clock (useNowMinute) re-renders what reads it on every wall-clock minute, which is right, but a
// measurement that straddles one counts that commit too (2 of 15 local runs: "c2 StartedThreadTelemetryActive:
// store#0=<minute>"). A measurement starts at least this long before the next minute and fails loudly if it ran past it.
const MINUTE_MARGIN_MS = 5000
const minuteNow = () => new Date().toISOString().slice(0, 16)

async function measure(label: string, change: () => void): Promise<RenderCounts> {
  await parkPointer()
  await quiet()
  const untilNextMinute = 60_000 - (Date.now() % 60_000)
  if (untilNextMinute < MINUTE_MARGIN_MS) {
    await sleep(untilNextMinute + 50)
    await quiet()
  }
  const minute = minuteNow()
  resetRenderCounts()
  change()
  await frames(4)
  await quiet()
  const counts = readRenderCounts()
  if (minuteNow() !== minute) throw new Error(label + ': the measurement ran past a minute boundary, so the minute clock\'s commit is in its counts')
  console.log(label + ': commits=' + counts.commits + ' renders=' + counts.total + ' | ' + topRenders(counts, 12) + '\n  causes: ' + counts.causes.join(' ; '))
  return counts
}

let fake: FakeHost
let client: HostClient
let root: Root
let host: HTMLDivElement
let away: HTMLDivElement
let ui: UiStore

beforeAll(async () => {
  await page.viewport(1440, 900)
  // Park Playwright's real mouse pointer outside the sidebar before mounting App (matching
  // rowTooltip.browser.test.tsx). A synthetic PointerEvent does not move Chromium's real cursor,
  // leaving a hovered sidebar row whose closed Base UI TooltipTrigger fires mouseleave ->
  // store.setOpen(false, 'trigger-hover') -> spurious c2 TooltipRoot commit on Linux CI.
  away = document.createElement('div')
  away.style.cssText = 'position:fixed;right:0;bottom:0;width:20px;height:20px;z-index:999999'
  away.dataset.testid = 'pointer-away'
  document.body.append(away)
  await userEvent.hover(page.getByTestId('pointer-away'))
  fake = new FakeHost(withPerfThreads(demoWorld()))
  client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  ui = new UiStore({ mode: 'threads', threadId: 'perf-thread-40', sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  // As main.tsx: the threads route chunk (app/workspaceRoutes.tsx) loads before the first render.
  await preloadWorkspaceRoutes()
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await vi.waitFor(() => expect(document.querySelectorAll('[data-testid="sidebar-row-card"]').length).toBeGreaterThan(5), { timeout: 20000 })
  await vi.waitFor(() => expect(document.querySelector('[data-timeline="perf-thread-40"]')).not.toBeNull(), { timeout: 20000 })
  await userEvent.hover(page.getByTestId('pointer-away'))
  expect(document.querySelector('[data-testid="sidebar-row-card"]:hover')).toBeNull()
  await quiet(700)
  setRenderDiagnosis(true, ['SortableThreadRow', 'SidebarThreadRow', 'SidebarThreadHoverPreview', 'Goat2SidebarLaunchGroup', 'ThreadSidebarList'])
}, 60000)

afterAll(() => { root.unmount(); client.close(); host.remove(); away.remove() })

it('loads the profiled world: 140 cards, 11 running, with folded launches', () => {
  const cards = Object.values(client.getSnapshot().state.cards)
  expect(cards).toHaveLength(PERF_TOTAL_CARDS)
  expect(cards.filter((c) => c.status === 'running')).toHaveLength(PERF_RUNNING_CARDS)
  // The launched threads are folded under their launcher: no row of their own while the group is closed.
  expect(document.querySelector('[data-sidebar-row="' + perfLaunchedId(0, 0) + '"]')).toBeNull()
})

// A changed visible row wakes the sidebar. Read synchronization observes the host without a React render.
const ALLOWED_ORIGINS = new Set(['ThreadSidebarCards'])
const THREAD_SCREEN = ['Workspace', 'ThreadMode', 'ThreadColumn', 'UserMessageRow', 'AssistantMessageTimelineRow', 'MarkdownParagraph']
const ROWS = ['SidebarRowItem', 'SidebarThreadHoverPreview', 'SortableThreadRow', 'SidebarThreadRow']
const rendered = (counts: RenderCounts, names: ReadonlyArray<string>) => names.reduce((n, name) => n + (counts.byName.get(name) ?? 0), 0)

// goat2 eae221da8: 6 commits, 786 renders (Workspace=1, the open timeline twice, every sidebar row twice).
it('a running thread\'s card change re-renders only its own sidebar row', async () => {
  const running = Object.values(client.getSnapshot().state.cards).find((c) => c.status === 'running' && c.id.startsWith('perf-thread-') && c.id !== 'perf-thread-40')!
  const counts = await measure('running card change', () => fake.setCardContextUsage(running.id, { usedTokens: 1234 }))
  expect(counts.commits).toBe(1)
  expect([...counts.origins.keys()].filter((name) => !ALLOWED_ORIGINS.has(name)), counts.causes.join(' ; ')).toEqual([])
  expect(rendered(counts, THREAD_SCREEN)).toBe(0)
  expect(counts.byName.get('SidebarRowItem') ?? 0).toBeLessThanOrEqual(1)
  expect(counts.total, topRenders(counts, 30)).toBeLessThan(80)
})

// goat2 eae221da8: 3 commits, 571 renders for a thread nobody can see; 124cbe6f24: 1 commit, 32 renders (the list
// container). PERF-P0-05: the list tells its cards store which launched threads it folds out of sight, and a running
// one's routine frame (the host fold's ROUTINE_CARD_FIELDS) keeps the cards the sidebar has: nothing renders.
it('a folded launched thread\'s routine card change renders nothing', async () => {
  const counts = await measure('folded launched card change', () => fake.setCardContextUsage(perfLaunchedId(0, 0), { usedTokens: 4321 }))
  expect(client.getSnapshot().state.cards[perfLaunchedId(0, 0)]?.contextUsage?.usedTokens).toBe(4321)
  expect(counts.commits, counts.causes.join(' ; ')).toBe(0)
  expect(counts.total, topRenders(counts, 30)).toBe(0)
})

it('measures the open settled shelf', async () => {
  const rows = () => document.querySelectorAll('[data-testid="sidebar-row-card"]').length
  const closed = rows()
  const opened = await measure('open settled shelf', () => (document.querySelector('[data-testid="sidebar-settled-header"] button') as HTMLButtonElement).click())
  await vi.waitFor(() => expect(rows()).toBeGreaterThan(closed))
  const more = [...document.querySelectorAll('button')].filter((b) => /^Show \d+ more$/.test(b.textContent ?? '')).length
  const running = Object.values(client.getSnapshot().state.cards).find((c) => c.status === 'running' && c.id.startsWith('perf-thread-') && c.id !== 'perf-thread-40')!
  const change = await measure('running card change, shelf open', () => fake.setCardContextUsage(running.id, { usedTokens: 999 }))
  const willChange = () => [...document.querySelectorAll('body *')].filter((el) => getComputedStyle(el).willChange !== 'auto').length
  const openWillChange = willChange()
  for (let i = 0; i < 10; i++) {
    const button = [...document.querySelectorAll('button')].find((b) => /^Show \d+ more$/.test(b.textContent ?? ''))
    if (!button) break
    button.click()
    await frames(3)
  }
  await quiet()
  console.log('SHELF ALL rows=' + rows() + ' elements=' + document.querySelectorAll('body *').length + ' willChange=' + willChange() + ' (open: ' + openWillChange + ')')
  console.log('SHELF rows closed=' + closed + ' open=' + rows() + ' showMore=' + more + ' elements=' + document.querySelectorAll('body *').length + ' openRenders=' + opened.total + ' changeRenders=' + change.total)
})

it('keeps the new-thread draft quiet while the sidebar updates and can open a thread', async () => {
  ui.set({ threadId: null })
  await quiet()
  const rowFor = (id: string) => document.querySelector<HTMLElement>(`[data-sidebar-row$=":${id}"]`)
  const running = Object.values(client.getSnapshot().state.cards).find((c) => c.status === 'running' && rowFor(c.id))!
  expect(running).toBeDefined()
  const counts = await measure('new draft unrelated card change', () => fake.setCardContextUsage(running.id, { usedTokens: 8765 }))
  expect(client.getSnapshot().state.cards[running.id]?.contextUsage?.usedTokens).toBe(8765)
  expect(counts.byName.get('ThreadMode') ?? 0, topRenders(counts, 30)).toBe(0)
  expect(counts.byName.get('ThreadColumn') ?? 0, topRenders(counts, 30)).toBe(0)
  expect(counts.byName.get('SidebarThreadRow') ?? 0).toBeGreaterThan(0)
  const row = rowFor(running.id)
  expect(row).not.toBeNull()
  row!.click()
  await vi.waitFor(() => expect(ui.get().threadId).toBe(running.id))
  await vi.waitFor(() => expect(document.querySelector(`[data-timeline="${running.id}"]`)).not.toBeNull())
})

// PERF-P0-05: opening the group draws the folded thread's row; its held routine frame does not hide it.
it('opens a folded launch group after a held routine frame and draws its launched rows', async () => {
  ui.set({ threadId: 'perf-thread-40' })
  await quiet()
  const childRow = () => document.querySelector('[data-sidebar-row$=":' + perfLaunchedId(0, 0) + '"]')
  const toggle = () => document.querySelector<HTMLButtonElement>('[data-launch-group$="perf-launcher-1"] button[aria-expanded]')
  await vi.waitFor(() => expect(toggle()).not.toBeNull())
  expect(childRow()).toBeNull()
  fake.setCardContextUsage(perfLaunchedId(0, 0), { usedTokens: 5555 })
  await quiet()
  toggle()!.click()
  await vi.waitFor(() => expect(childRow()).not.toBeNull())
  expect(childRow()!.textContent).toContain('Launched 1.1')
  toggle()!.click()
  await vi.waitFor(() => expect(childRow()).toBeNull())
  localStorage.removeItem('goat:sidebar:launch-groups-expanded')
})
