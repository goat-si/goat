// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): the web app at the owner's load (demoOwnerLoad.ts: 150 local
// threads with 24 running, 36 relayed threads on 3 machines with 12 running, one 1,000-turn thread). Measures what a
// person waits for or what runs behind their back: the first render, a card change of a local and of a remote thread,
// a burst of remote reports, opening and paging back the long thread, appending to it and scrolling it, and the Settings
// and Fleet pages with cards still changing. Numbers are printed (Q5 ...); budgets live in the assertions.
import { readRenderCounts, resetRenderCounts, setRenderDiagnosis, topRenders } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { preloadWorkspaceRoutes } from '../app/workspaceRoutes.tsx'
import { page } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost, item } from '../host/fakeHost'
import { OWNER_LONG_THREAD, OWNER_PEERS, ownerRemoteId, withOwnerLoad } from '../test/demoOwnerLoad'
import { wireFrames } from '../test/demoPerfSubagents'
import { threadKey } from '../host/threadIdentity'
import { UiStore } from '../ui-state/uiState'
import { frames, longTaskRecorder, startProfile } from '../test/mainThreadProbe'
import { measure, quiet, rendererMetrics, delta, until } from '../test/ownerLoadProbe'

vi.setConfig({ testTimeout: 180_000 })

/** v1 Schema decoding while 5 turns are appended to a thread with 2,000 items loaded (see the long-thread append test). */
const SCHEMA_DECODE_BUDGET_MS = 30

let fake: FakeHost
let client: HostClient
let ui: UiStore
let root: Root
let host: HTMLDivElement
const fakeInternals = () => fake as unknown as { emit(frame: unknown): void; append(t: unknown, ev: unknown): void; touch(t: unknown, patch: Record<string, unknown>): void; world: { threads: Record<string, { card: { id: string } }> } }
/** What the host sends after a running thread finishes an item: new updatedAt, appliedSeq, cardSeq and latest answer. */
const routineFrame = (id: string, n: number) => { const internals = fakeInternals(); internals.touch(internals.world.threads[id], { latestAnswerExcerpt: 'Finished step ' + n + ' of the investigation.' }) }
const ROW_COMPONENTS = ['SidebarRowItem', 'SortableThreadRow', 'SidebarThreadRow', 'SidebarThreadHoverPreview']
const rowRenders = (c: { counts: { byName: ReadonlyMap<string, number> } }) => ROW_COMPONENTS.reduce((n, name) => n + (c.counts.byName.get(name) ?? 0), 0)
/** Items loaded into the long thread's view. */
const loadedItems = () => client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.lines.filter((l) => l.type === 'item.completed').length ?? 0
/** Items the fresh replay left on the host inside settled turns (foldSettledTurns, Perf-R6a); a fold row loads them. */
const foldedItems = () => client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.foldedTurns?.reduce((n, turn) => n + turn.omittedItems, 0) ?? 0
/** The thread's items the view holds: loaded, or folded and a click away. Paging back reaches all of them. */
const timelineItems = () => loadedItems() + foldedItems()
const runningLocal = () => Object.values(client.getSnapshot().state.cards).filter((c) => c.status === 'running' && !c.machine && c.id.startsWith('owner-thread-'))

// As main.tsx: the bots and threads route chunks (app/workspaceRoutes.tsx) load before the first render.
beforeAll(() => preloadWorkspaceRoutes())

beforeAll(async () => {
  await page.viewport(1440, 900)
  fake = new FakeHost(withOwnerLoad(demoWorld()))
  // Frames decoded per message as over the WebSocket (unchanged nested card fields are new objects each frame).
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  ui = new UiStore({ mode: 'threads', threadId: OWNER_LONG_THREAD, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
}, 60_000)

afterAll(() => { root?.unmount(); client.close(); host.remove() })

it('first render: sidebar rows and the open long thread', async () => {
  resetRenderCounts()
  const tasks = longTaskRecorder()
  const before = await rendererMetrics()
  const start = performance.now()
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  const rowsMs = await until(() => document.querySelectorAll('[data-testid="sidebar-row-card"]').length > 5)
  const timelineMs = await until(() => (document.querySelector('[data-timeline="' + OWNER_LONG_THREAD + '"]')?.textContent ?? '').includes('Turn 1000:'))
  const firstPaint = performance.now() - start
  await quiet()
  const settled = performance.now() - start
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  const long = tasks.stop().summary
  console.log('Q5 FIRST RENDER ' + JSON.stringify({ rowsMs: Math.round(rowsMs), timelineMs: Math.round(firstPaint), settledMs: Math.round(settled), commits: counts.commits, renders: counts.total, ...delta(before, after), nodes: after.nodes, rows: document.querySelectorAll('[data-testid="sidebar-row-card"]').length, cards: Object.keys(client.getSnapshot().state.cards).length, longTasks: long }) + ' | ' + topRenders(counts, 16))
  expect(timelineMs).toBeGreaterThanOrEqual(0)
  expect(Object.values(client.getSnapshot().state.cards).filter((c) => c.machine).length).toBe(OWNER_PEERS.length * 12)
})

const elements = () => document.getElementsByTagName('*').length

// The cold render above also waits for the dev server to compile lazy chunks on first use; a remount on the same client
// (chunks loaded, cards and the open thread held) is React's own mount cost for the screen.
it('remounts the threads screen on the same client', async () => {
  root.unmount()
  await quiet()
  resetRenderCounts()
  const tasks = longTaskRecorder()
  const before = await rendererMetrics()
  const start = performance.now()
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await until(() => (document.querySelector('[data-timeline="' + OWNER_LONG_THREAD + '"]')?.textContent ?? '').includes('Turn 1000:') && document.querySelectorAll('[data-testid="sidebar-row-card"]').length > 5)
  const paint = performance.now() - start
  await quiet()
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  console.log('Q5 REMOUNT ' + JSON.stringify({ paintMs: Math.round(paint), settledMs: Math.round(performance.now() - start), commits: counts.commits, renders: counts.total, ...delta(before, after), longTasks: tasks.stop().summary }) + ' | ' + topRenders(counts, 12))
})

it('idle on the threads screen (calibration: nothing changes)', async () => {
  const costs: Awaited<ReturnType<typeof measure>>[] = []
  for (let n = 0; n < 5; n++) costs.push(await measure('threads idle ' + n, () => {}, 250))
  console.log('Q5 THREADS IDLE avg taskMs=' + Math.round(costs.reduce((s, c) => s + c.taskMs, 0) / costs.length * 10) / 10 + ' elements=' + elements())
})

// GOAT 1 keeps a running thread's sidebar shell while only its streaming fields move (quietCards.ts). Before: 51 renders
// and the row re-rendered for every finished item of every running thread, local or relayed.
it('a running thread\'s routine card frame re-renders no sidebar row, local or relayed', async () => {
  const local = runningLocal().slice(0, 5).map((c) => c.id)
  const remote = [0, 1, 2].map((p) => ownerRemoteId(p, 0))
  const costs: Awaited<ReturnType<typeof measure>>[] = []
  for (const [n, id] of [...local, ...remote].entries()) costs.push(await measure('routine frame ' + n, () => routineFrame(id, n), 250))
  const rows = costs.reduce((s, c) => s + rowRenders(c), 0)
  const renders = Math.round(costs.reduce((s, c) => s + c.renders, 0) / costs.length * 10) / 10
  console.log('Q5 ROUTINE FRAME avg ' + JSON.stringify({ renders, rowRenders: rows, taskMs: Math.round(costs.reduce((s, c) => s + c.taskMs, 0) / costs.length * 10) / 10 }))
  expect(client.getSnapshot().state.cards[local[0]!]?.latestAnswerExcerpt).toBe('Finished step 0 of the investigation.')
  expect(rows).toBe(0)
  expect(renders).toBeLessThan(5)
})

it('a running thread\'s real change still shows in its row at once', async () => {
  const id = runningLocal()[0]!.id
  const internals = fakeInternals()
  internals.touch(internals.world.threads[id], { title: 'Renamed while running' })
  await until(() => document.querySelector('nav, [data-sidebar]')?.textContent?.includes('Renamed while running') === true || document.body.textContent?.includes('Renamed while running') === true, 5000)
  const remote = ownerRemoteId(1, 1)
  internals.touch(internals.world.threads[remote], { title: 'Remote renamed while running' })
  await until(() => document.body.textContent?.includes('Remote renamed while running') === true, 5000)
})

it('a local running thread\'s card change', async () => {
  const ids = runningLocal().slice(0, 10).map((c) => c.id)
  const costs: Awaited<ReturnType<typeof measure>>[] = []
  for (const [n, id] of ids.entries()) costs.push(await measure('local card change ' + n, () => fake.setCardContextUsage(id, { usedTokens: 1000 + n }), 250))
  const avg = (k: 'renders' | 'taskMs' | 'commits') => Math.round(costs.reduce((s, c) => s + c[k], 0) / costs.length * 10) / 10
  console.log('Q5 LOCAL CARD CHANGE avg ' + JSON.stringify({ commits: avg('commits'), renders: avg('renders'), taskMs: avg('taskMs') }))
})

it('a remote thread\'s card change (relayed from another machine)', async () => {
  const costs: Awaited<ReturnType<typeof measure>>[] = []
  setRenderDiagnosis(true)
  for (let n = 0; n < 10; n++) {
    if (n === 1) setRenderDiagnosis(false)
    const id = ownerRemoteId(n % OWNER_PEERS.length, n % 4)
    costs.push(await measure('remote card change ' + n, () => fake.setCardContextUsage(id, { usedTokens: 2000 + n }), 250))
  }
  expect(client.getSnapshot().state.cards[threadKey(ownerRemoteId(0, 0), OWNER_PEERS[0])]?.contextUsage?.usedTokens).toBeGreaterThan(1999)
  const avg = (k: 'renders' | 'taskMs' | 'commits') => Math.round(costs.reduce((s, c) => s + c[k], 0) / costs.length * 10) / 10
  console.log('Q5 REMOTE CARD CHANGE avg ' + JSON.stringify({ commits: avg('commits'), renders: avg('renders'), taskMs: avg('taskMs') }))
})

it('a burst of remote reports: 60 relayed card changes in 6 s', async () => {
  await quiet()
  resetRenderCounts()
  const tasks = longTaskRecorder()
  const before = await rendererMetrics()
  for (let n = 0; n < 60; n++) {
    const p = n % OWNER_PEERS.length
    fake.setCardContextUsage(ownerRemoteId(p, n % 12), { usedTokens: 3000 + n })
    await new Promise((r) => setTimeout(r, 100))
  }
  await quiet()
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  console.log('Q5 REMOTE BURST 60 ' + JSON.stringify({ commits: counts.commits, renders: counts.total, ...delta(before, after), perChangeMs: Math.round((after.taskMs - before.taskMs) / 60 * 10) / 10, longTasks: tasks.stop().summary }) + ' | ' + topRenders(counts, 14))
})

it('appends a turn to the long thread with only its tail loaded', async () => {
  const costs: Awaited<ReturnType<typeof measure>>[] = []
  for (let n = 0; n < 3; n++) costs.push(await measure('tail append ' + n, appendTurn, 250))
  const avg = (k: 'renders' | 'taskMs' | 'commits') => Math.round(costs.reduce((s, c) => s + c[k], 0) / costs.length * 10) / 10
  console.log('Q5 TAIL APPEND avg ' + JSON.stringify({ commits: avg('commits'), renders: avg('renders'), taskMs: avg('taskMs'), items: timelineItems() }))
})

it('pages the long thread back to 3,000 items', async () => {
  const pages: Array<{ items: number; ms: number; taskMs: number; renders: number }> = []
  await quiet()
  while (client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.hasOlder) {
    const had = client.getSnapshot().state.threads[OWNER_LONG_THREAD]!.lines.length
    resetRenderCounts()
    const before = await rendererMetrics()
    const start = performance.now()
    client.readOlder(OWNER_LONG_THREAD, 500)
    await until(() => (client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.lines.length ?? 0) > had && !client.getSnapshot().state.threads[OWNER_LONG_THREAD]?.pageReqId)
    await quiet(250)
    const after = await rendererMetrics()
    pages.push({ items: timelineItems(), ms: Math.round(performance.now() - start), taskMs: Math.round(after.taskMs - before.taskMs), renders: readRenderCounts().total })
  }
  console.log('Q5 PAGE BACK ' + JSON.stringify({ pages: pages.length, items: timelineItems(), loaded: loadedItems(), folded: foldedItems(), lines: client.getSnapshot().state.threads[OWNER_LONG_THREAD]!.lines.length, nodes: (await rendererMetrics()).nodes, first: pages.slice(0, 2), last: pages.slice(-2), totalTaskMs: pages.reduce((s, p) => s + p.taskMs, 0) }))
  expect(timelineItems()).toBeGreaterThanOrEqual(2000)
})

let turn = 0
function appendTurn() {
  const internals = fakeInternals()
  const t = internals.world.threads[OWNER_LONG_THREAD]
  const n = 100_000 + turn++
  const runId = OWNER_LONG_THREAD + '-live-run-' + n
  const inputId = OWNER_LONG_THREAD + '-live-input-' + n
  const at = new Date().toISOString()
  internals.append(t, { type: 'input.accepted', inputId, from: { kind: 'user' }, mode: 'followup', text: 'Live step ' + n, clientRequestId: inputId })
  internals.append(t, { type: 'run.started', runId, inputIds: [inputId], generation: 1, engineRef: null })
  internals.append(t, { type: 'item.completed', runId, engineLocator: null, item: item(OWNER_LONG_THREAD, runId, 'live-answer-' + n, at, { type: 'assistant_message', messageId: 'live-answer-' + n, text: 'Live answer ' + n + ': done.', streaming: false }) })
  internals.append(t, { type: 'run.finished', runId, outcome: 'completed' })
}

it('appends a turn to the long thread with thousands of items loaded', async () => {
  const costs: Awaited<ReturnType<typeof measure>>[] = []
  // Self time in effect/Schema while the 5 turns land: v1's item decoder. Before the decode cache every new log line
  // decoded all 2,000 loaded items again (5 turns: 186 ms production, 235 ms dev); after, only the new items (6 ms).
  const profile = await startProfile(500, /\/(Schema|SchemaAST|SchemaParser)[-.]/)
  for (let n = 0; n < 5; n++) costs.push(await measure('long thread append ' + n, appendTurn, 250))
  const schema = await profile.stop()
  console.log('Q5 LONG APPEND PROFILE ' + JSON.stringify(schema))
  await until(() => (document.querySelector('[data-timeline="' + OWNER_LONG_THREAD + '"]')?.textContent ?? '').includes('Live answer 100007'))
  const avg = (k: 'renders' | 'taskMs' | 'commits') => Math.round(costs.reduce((s, c) => s + c[k], 0) / costs.length * 10) / 10
  console.log('Q5 LONG APPEND avg ' + JSON.stringify({ commits: avg('commits'), renders: avg('renders'), taskMs: avg('taskMs'), items: timelineItems(), schemaMs: schema.matchedMs }))
  expect(timelineItems()).toBeGreaterThanOrEqual(2000)
  expect(schema.matchedMs, schema.callers?.join(' ; ')).toBeLessThan(SCHEMA_DECODE_BUDGET_MS)
})

it('scrolls the long thread from the bottom up', async () => {
  const scroller = document.querySelector('[data-timeline="' + OWNER_LONG_THREAD + '"] .messages-timeline-scroll') ?? document.querySelector('.messages-timeline-scroll')
  expect(scroller).not.toBeNull()
  const el = scroller as HTMLElement
  await quiet()
  const tasks = longTaskRecorder()
  const before = await rendererMetrics()
  const gaps: number[] = []
  let last = performance.now()
  for (let i = 0; i < 240; i++) {
    el.scrollTop = Math.max(0, el.scrollTop - 600)
    await frames(1)
    const now = performance.now(); gaps.push(now - last); last = now
  }
  const after = await rendererMetrics()
  const sorted = [...gaps].sort((a, b) => a - b)
  console.log('Q5 SCROLL ' + JSON.stringify({ frames: gaps.length, p50: Math.round(sorted[120]!), p95: Math.round(sorted[228]!), max: Math.round(sorted.at(-1)!), over50: gaps.filter((g) => g > 50).length, ...delta(before, after), scrollTop: Math.round(el.scrollTop), scrollHeight: el.scrollHeight, longTasks: tasks.stop().summary }))
})

for (const mode of ['settings', 'fleet'] as const) {
  it('opens ' + mode + ' and keeps it quiet while cards change', async () => {
    const open = await measure('open ' + mode, () => ui.set({ mode }), 500)
    const nodes = elements()
    const idle = []
    for (let n = 0; n < 3; n++) idle.push(await measure(mode + ' idle ' + n, () => {}, 250))
    const ids = runningLocal().slice(0, 5).map((c) => c.id)
    const changes: Awaited<ReturnType<typeof measure>>[] = []
    for (const [n, id] of ids.entries()) changes.push(await measure(mode + ' local card change ' + n, () => fake.setCardContextUsage(id, { usedTokens: 5000 + n }), 250))
    for (let n = 0; n < 5; n++) changes.push(await measure(mode + ' remote card change ' + n, () => fake.setCardContextUsage(ownerRemoteId(n % 3, n), { usedTokens: 6000 + n }), 250))
    const avg = (k: 'renders' | 'taskMs' | 'commits') => Math.round(changes.reduce((s, c) => s + c[k], 0) / changes.length * 10) / 10
    console.log('Q5 ' + mode.toUpperCase() + ' ' + JSON.stringify({ openRenders: open.renders, openTaskMs: open.taskMs, elements: nodes, idleTaskMs: Math.round(idle.reduce((s, c) => s + c.taskMs, 0) / idle.length * 10) / 10, changeCommits: avg('commits'), changeRenders: avg('renders'), changeTaskMs: avg('taskMs') }))
    await measure('back to threads from ' + mode, () => ui.set({ mode: 'threads', threadId: OWNER_LONG_THREAD }), 500)
  })
}

