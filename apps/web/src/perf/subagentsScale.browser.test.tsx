// Part 3 #4 (docs/lanes/goat2_ts_p3_many_agents_perf.md): a thread with 30 running subagents on the PRD Part 11 world
// (140 cards, 11 running). While 30 children stream card frames (30 per second, what 30 running children's finished items
// send), the thread view (subagent summary, inline rows, composer banner), the Agents tab and the sidebar launch group
// must stay cheap: counted React commits and renders (DevTools-style commit hook), long tasks, frame intervals, typing
// latency in the composer and scroll frame rate. Each scenario prints one SUBAGENTS_PERF line.
import { readRenderCounts, resetRenderCounts, setRenderDiagnosis, topRenders, type RenderCounts } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { Profiler } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost } from '../host/fakeHost'
import { withPerfThreads } from '../test/demoPerfThreads'
import { finishSwarmThread, SWARM_LAUNCHER, SWARM_PARENT, SWARM_SIZE, streamSwarm, swarmChildId, swarmLaunchedId, wireFrames, withSubagentSwarm } from '../test/demoPerfSubagents'
import { UiStore } from '../ui-state/uiState'
import { longTaskRecorder } from '../test/mainThreadProbe'

vi.setConfig({ testTimeout: 120000 })
const env = import.meta.env as Record<string, string | undefined>

const WINDOW_MS = 5000
const FRAMES_PER_SECOND = 30
const children = Array.from({ length: SWARM_SIZE }, (_, i) => swarmChildId(i))
const launched = Array.from({ length: SWARM_SIZE }, (_, i) => swarmLaunchedId(i))
const THREAD_SCREEN = ['Workspace', 'ThreadMode', 'ThreadColumn', 'UserMessageRow', 'AssistantMessageTimelineRow', 'MarkdownParagraph']
/** The timeline below ThreadColumn: what a keystroke or an agents publish must not repaint. */
const TIMELINE = ['MessagesTimeline', 'UserMessageRow', 'AssistantMessageTimelineRow', 'MarkdownParagraph']

/** React's own commit time for the whole app (Profiler actualDuration), summed. */
let reactMs = 0
const frames = (n: number) => new Promise<void>((resolve) => { const step = (k: number) => k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1)); step(n) })
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))
const pct = (values: number[], p: number) => { const s = [...values].sort((a, b) => a - b); return s.length ? s[Math.min(s.length - 1, Math.ceil(s.length * p) - 1)]! : 0 }
const rendered = (counts: RenderCounts, names: ReadonlyArray<string>) => names.reduce((n, name) => n + (counts.byName.get(name) ?? 0), 0)

/** rAF intervals until stop(): p95 interval and the share of frames longer than 25 ms (a dropped frame at 60 Hz). */
function frameProbe() {
  const times: number[] = []
  let on = true
  const step = (t: number) => { times.push(t); if (on) requestAnimationFrame(step) }
  requestAnimationFrame(step)
  return () => {
    on = false
    const gaps = times.slice(1).map((t, i) => t - times[i]!)
    return { frameP95Ms: Math.round(pct(gaps, 0.95) * 10) / 10, longFrameShare: Math.round(1000 * gaps.filter((g) => g > 25).length / Math.max(1, gaps.length)) / 1000 }
  }
}

/** Types n characters into the open composer, one per frame; latency = insertText to the next frame. */
async function typingLatency(n: number) {
  const editor = document.querySelector<HTMLElement>('[data-chat-composer-surface="true"] [contenteditable="true"]')
  expect(editor, 'composer editor').not.toBeNull()
  editor!.focus()
  const samples: number[] = []
  for (let i = 0; i < n; i++) {
    const t0 = performance.now()
    document.execCommand('insertText', false, 'x')
    await frames(1)
    samples.push(performance.now() - t0)
    await sleep(60)
  }
  for (let i = 0; i < n; i++) document.execCommand('delete')
  return { typeP50Ms: Math.round(pct(samples, 0.5) * 10) / 10, typeP95Ms: Math.round(pct(samples, 0.95) * 10) / 10 }
}

/** Scrolls el top to bottom over 90 frames: frames per second and the share of frames over 25 ms. */
async function scrollFps(el: HTMLElement) {
  const times: number[] = []
  await new Promise<void>((resolve) => {
    const step = (t: number) => {
      times.push(t)
      const k = times.length - 1
      el.scrollTop = (el.scrollHeight - el.clientHeight) * (k <= 45 ? k / 45 : (90 - k) / 45)
      if (times.length < 91) requestAnimationFrame(step); else resolve()
    }
    requestAnimationFrame(step)
  })
  const gaps = times.slice(1).map((t, i) => t - times[i]!)
  return { scrollFps: Math.round(10000 * gaps.length / (times.at(-1)! - times[0]!)) / 10, scrollLongShare: Math.round(1000 * gaps.filter((g) => g > 25).length / gaps.length) / 1000, scrollRange: el.scrollHeight - el.clientHeight }
}

/** One window of WINDOW_MS while the given threads stream FRAMES_PER_SECOND card frames; extra() runs inside it. */
async function streamingWindow(label: string, ids: readonly string[], extra: () => Promise<Record<string, number>> = async () => ({})) {
  await sleep(1500)
  resetRenderCounts()
  reactMs = 0
  const longTasks = longTaskRecorder()
  const probe = frameProbe()
  const stop = streamSwarm(fake, ids, FRAMES_PER_SECOND)
  const start = performance.now()
  await sleep(1000)
  const more = await extra()
  await sleep(Math.max(0, WINDOW_MS - (performance.now() - start)))
  const sent = stop()
  const frame = probe()
  const tasks = longTasks.stop().summary
  const counts = readRenderCounts()
  const result = { scenario: label, cardFrames: sent, commits: counts.commits, renders: counts.total, reactMs: Math.round(reactMs), threadScreenRenders: rendered(counts, THREAD_SCREEN), threadModeRenders: counts.byName.get('ThreadMode') ?? 0, timelineRenders: rendered(counts, TIMELINE), longTaskMs: tasks.totalMs, longTasks: tasks.count, ...frame, ...more }
  console.log('SUBAGENTS_PERF ' + JSON.stringify(result) + '\n  top: ' + topRenders(counts, 20) + '\n  origins: ' + [...counts.origins.entries()].map(([k, v]) => k + '=' + v).join(', ') + (env.VITE_GOAT2_PERF_CAUSES ? '\n  causes: ' + counts.causes.filter((c) => new RegExp(env.VITE_GOAT2_PERF_CAUSES!).test(c)).slice(0, 40).join(' ; ') : ''))
  return { result, counts }
}

let fake: FakeHost
let client: HostClient
let root: Root
let host: HTMLDivElement
let ui: UiStore
let coldOpenMs = 0

const summaryText = () => document.querySelector('[data-timeline="' + SWARM_PARENT + '"]')?.textContent ?? ''

beforeAll(async () => {
  await page.viewport(1440, 900)
  fake = new FakeHost(withSubagentSwarm(withPerfThreads(demoWorld())))
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  ui = new UiStore({ mode: 'threads', threadId: SWARM_PARENT, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  root = createRoot(host)
  const t0 = performance.now()
  root.render(<Profiler id="app" onRender={(_id, _phase, ms) => { reactMs += ms }}><HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider></Profiler>)
  await vi.waitFor(() => expect(summaryText()).toContain('Kicked off 30 agents'), { timeout: 30000, interval: 5 })
  coldOpenMs = Math.round(performance.now() - t0)
  setRenderDiagnosis(true, [])
}, 60000)

afterAll(() => { root.unmount(); client.close(); host.remove() })

it('opens the swarm thread: summary of 30 running subagents', async () => {
  expect(summaryText()).toContain('30 working')
  // Switch away and back: what opening the thread from the sidebar costs once the app runs.
  ui.set({ threadId: 'perf-thread-40' })
  await vi.waitFor(() => expect(document.querySelector('[data-timeline="perf-thread-40"]')).not.toBeNull(), { timeout: 20000 })
  await sleep(1500)
  resetRenderCounts()
  const t0 = performance.now()
  ui.set({ threadId: SWARM_PARENT })
  await vi.waitFor(() => expect(summaryText()).toContain('Kicked off 30 agents'), { timeout: 20000, interval: 5 })
  const switchMs = Math.round(performance.now() - t0)
  await frames(2)
  const counts = readRenderCounts()
  console.log('SUBAGENTS_PERF ' + JSON.stringify({ scenario: 'open', coldOpenMs, switchMs, switchCommits: counts.commits, switchRenders: counts.total }))
})

// goat2 cf70b53da8: 524 commits, 35,235 renders, 1,313 ms React, 775 thread-screen renders in 5 s (ThreadMode woke on
// every child frame through the thread-scoped cards). With GOAT 1's quiet rule (threadScopedCards.ts): 301, 3,585, 249 ms, 25.
it('thread view: 30 children streaming wake the thread screen at most twice a second', async () => {
  const { result } = await streamingWindow('thread view', children)
  // The summary stays right: still 30 working; a child that finishes shows at once on the thread screen.
  expect(summaryText()).toContain('30 working')
  expect(result.threadScreenRenders, 'thread screen renders in ' + WINDOW_MS + ' ms').toBeLessThanOrEqual(2 * WINDOW_MS / 1000 * THREAD_SCREEN.length)
  // S2: the screen draws only the agent count from the agents projection; the 1 s publishes reach ThreadColumn alone.
  // goat2 de5ad65c4b: ThreadMode 5, timeline 20 (each publish repainted every row).
  expect(result.threadModeRenders, 'ThreadMode renders').toBeLessThanOrEqual(1)
  expect(result.timelineRenders, 'timeline renders').toBeLessThanOrEqual(2)
})

it('typing in the composer while 30 children stream', async () => {
  const { result } = await streamingWindow('typing while streaming', children, () => typingLatency(20))
  expect((result as typeof result & { typeP95Ms: number }).typeP95Ms).toBeGreaterThan(0)
  // S2: a keystroke re-renders ThreadColumn (it holds the draft) but not the timeline below it (GOAT 1 ChatView reads only
  // narrow draft fields, ChatView.tsx:564-583 @ 916b5ccc1b2). goat2 de5ad65c4b: about 100 timeline renders for 20 keys. What
  // remains is two repaints per burst from the timeline's own subscriptions (the main composer, the checkpoint list).
  expect(result.timelineRenders, 'timeline renders while typing 20 keys').toBeLessThanOrEqual(2 * TIMELINE.length)
})

// goat2 cf70b53da8: 550 commits, 55,561 renders, 1,417 ms React, 770 thread-screen renders in 5 s; after: 352, 4,619, 299 ms, 25.
it('agents list: the Agents tab with 30 running agents while they stream', async () => {
  const open = document.querySelector<HTMLButtonElement>('[aria-label="Open Agents in right panel"]')
  expect(open).not.toBeNull()
  open!.click()
  await vi.waitFor(() => expect(document.querySelector('[role="tab"][aria-label^="Agents"]')).not.toBeNull(), { timeout: 20000 })
  const list = () => document.querySelector<HTMLElement>('section[aria-label="Agents"]')
  await vi.waitFor(() => expect(list()?.querySelectorAll('[data-worker="sub"]')).toHaveLength(30))
  list()!.querySelector<HTMLButtonElement>('[data-worker-history]')!.click()
  await vi.waitFor(() => expect(list()?.querySelectorAll('[data-agent-row]').length ?? 0).toBeGreaterThan(5), { timeout: 20000 })
  const mountedRows = list()!.querySelectorAll('[data-agent-row]').length
  const scroller = () => [...list()!.querySelectorAll<HTMLElement>('div')].find((el) => el.scrollHeight > el.clientHeight + 10 && /auto|scroll/.test(getComputedStyle(el).overflowY)) ?? null
  const { result } = await streamingWindow('agents list', children, async () => {
    const el = scroller()
    return { mountedRows, ...(el ? await scrollFps(el) : { scrollFps: -1 }) }
  })
  expect(result.threadScreenRenders).toBeLessThanOrEqual(2 * WINDOW_MS / 1000 * THREAD_SCREEN.length)
})

it('sidebar launch group: 30 launched threads streaming, group open', async () => {
  const toggle = () => document.querySelector<HTMLButtonElement>('[data-launch-group$="' + SWARM_LAUNCHER + '"] > button')
  expect(toggle()).not.toBeNull()
  expect(toggle()!.textContent).toContain('30 threads · 30 running')
  const closed = await streamingWindow('sidebar group closed', launched)
  toggle()!.click()
  await vi.waitFor(() => expect(toggle()!.getAttribute('aria-expanded')).toBe('true'))
  const sidebar = document.querySelector<HTMLElement>('[data-thread-sidebar-list]')
  const scroller = sidebar ? ([sidebar, ...sidebar.querySelectorAll<HTMLElement>('div')].find((el) => el.scrollHeight > el.clientHeight + 10 && /auto|scroll/.test(getComputedStyle(el).overflowY)) ?? sidebar.closest<HTMLElement>('[data-slot="sidebar-content"]')) : null
  const open = await streamingWindow('sidebar group open', launched, async () => ({ rows: document.querySelectorAll('[data-testid="sidebar-row-card"]').length, ...(scroller ? await scrollFps(scroller) : { scrollFps: -1 }) }))
  expect(closed.result.threadScreenRenders).toBe(0)
  expect(open.result.threadScreenRenders).toBe(0)
})

// Last: it leaves 29 children running.
it('a child that finishes still shows on the thread screen', async () => {
  ui.set({ threadId: SWARM_PARENT })
  await vi.waitFor(() => expect(summaryText()).toContain('30 working'), { timeout: 20000 })
  expect(summaryText()).toContain('Waiting on 30 subagents')
  finishSwarmThread(fake, swarmChildId(SWARM_SIZE - 1))
  await vi.waitFor(() => expect(summaryText()).toContain('Waiting on 29 subagents'), { timeout: 3000 })
  await vi.waitFor(() => expect(summaryText()).toContain('29 working'), { timeout: 3000 })
})
