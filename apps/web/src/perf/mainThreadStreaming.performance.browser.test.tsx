// PERF-P1-04 (docs/lanes/goat2_perf_workers.md): main-thread long tasks (> 50 ms) and renderer heap on the threads screen
// at the profiled load (PRD Part 11: 140 thread cards, 11 running) while the open running thread streams markdown answers
// (prose, lists, a TypeScript code block, a table), each answer finishing as an assistant message as the host's log does.
// Long tasks come from a PerformanceObserver; a CDP CPU profile says which code they ran (self time by module group).
// The heap is read after a forced collection. Duration: VITE_GOAT2_PERF_STREAM_SECONDS (default 10); the heap run
// only with VITE_GOAT2_PERF_HEAP_MINUTES set (the lane's run: 10). Production React numbers: run with
// NODE_ENV=production and --mode production (the lane doc's commands).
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
import { withPerfThreads } from '../test/demoPerfThreads'
import { UiStore } from '../ui-state/uiState'
import { answerMarkdown, collectGarbage, frames, heapUsed, longTaskRecorder, startProfile, startTrace } from '../test/mainThreadProbe'

const env = import.meta.env as Record<string, string | undefined>
const STREAM_SECONDS = Number(env.VITE_GOAT2_PERF_STREAM_SECONDS ?? 10)
const HEAP_MINUTES = Number(env.VITE_GOAT2_PERF_HEAP_MINUTES ?? 0)
/** A fast model's answer rate, and how often the host flushes coalesced deltas as one text_append (goat2-host-ws
 * WsOptions.coalesce: 25 ms; GOAT 1 flushes Codex assistant text every 50 ms, CodexAdapterV2.ts:305 @ 916b5ccc1b2). */
const CHARS_PER_SECOND = Number(env.VITE_GOAT2_PERF_CHARS_PER_SECOND ?? 600)
const FLUSH_MS = Number(env.VITE_GOAT2_PERF_FLUSH_MS ?? 25)
/**
 * Budgets (docs/lanes/goat2_perf_timeline_layout.md), as shares of the busy main thread so they hold on any machine and
 * in React's dev build. Before the fix a non-subject `:has()` in app.css restyled every mounted timeline row on each
 * streamed update: style and layout took 88% of the busy time (94% after a long session) and layout forced by LegendList's
 * container measurement 63% (78%). After: 20% (19%) and 12% (11%). Production React on the 4-core Linux VM; the dev build
 * measured 80% (92%) and 58% (75%) before, 13% and 8% after.
 */
const STYLE_LAYOUT_SHARE_BUDGET = 0.4
/** Time in long tasks (> 50 ms) as a share of the streaming window; needs no trace, so it also runs where the CI
 * headless shell records none. Before: 47% (production, 20 s) / 30% (dev, 10 s); after: 2% / 3%. */
const LONG_TASK_SHARE_BUDGET = 0.15
const LEGEND_FORCED_LAYOUT_SHARE_BUDGET = 0.2
/** Answers streamed (fast) before the long-session trace: LegendList's timeline pool holds 14 rows, so this fills it. */
const LONG_SESSION_ANSWERS = 14

vi.setConfig({ testTimeout: (HEAP_MINUTES * 60 + STREAM_SECONDS + 120) * 1000 })

let fake: FakeHost
let client: HostClient
let root: Root
let host: HTMLDivElement
let openId = ''

// As main.tsx: the bots and threads route chunks (app/workspaceRoutes.tsx) load before the first render.
beforeAll(() => preloadWorkspaceRoutes())

beforeAll(async () => {
  await page.viewport(1440, 900)
  const world = withPerfThreads(demoWorld())
  openId = Object.values(world.threads).find((t) => t.card.status === 'running' && t.card.id.startsWith('perf-thread-'))!.card.id
  fake = new FakeHost(world)
  client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: openId, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await vi.waitFor(() => expect(document.querySelector('[data-timeline="' + openId + '"]')).not.toBeNull(), { timeout: 20000 })
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[openId]?.subId).toBeTruthy(), { timeout: 20000 })
  await new Promise((r) => setTimeout(r, 1000))
}, 60000)

afterAll(() => { root.unmount(); client.close(); host.remove() })

/** Answers streamed so far in this file: item ids stay unique across tests (a repeated id streams into a completed message,
 * which the timeline ignores, so every test after the first measured an idle page). */
let answerSeq = 0

/** Streams answers into the open thread until stop() is called (or `maxAnswers` finished, then `done` resolves); each
 * answer ends as an item.completed assistant message. */
function streamAnswers({ charsPerSecond = CHARS_PER_SECOND, maxAnswers = Infinity }: { charsPerSecond?: number; maxAnswers?: number } = {}) {
  const subId = client.getSnapshot().state.threads[openId]!.subId!
  const emit = fake as unknown as { emit(frame: unknown): void; append(t: unknown, ev: unknown): void; world: { threads: Record<string, unknown> } }
  const thread = emit.world.threads[openId]
  let running = true
  let answers = 0
  const firstSeq = answerSeq
  let chars = 0
  let appends = 0
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))
  const done = (async () => {
    while (running) {
      const seq = answerSeq++
      const itemId = 'perf-answer-' + seq
      const full = answerMarkdown(seq)
      // Wall-clock pacing: each flush sends what the model produced since the last one, however slow the page is.
      const start = performance.now()
      let offset = 0
      while (offset < full.length && running) {
        await sleep(FLUSH_MS)
        const due = Math.min(full.length, Math.floor(((performance.now() - start) / 1000) * charsPerSecond))
        if (due <= offset) continue
        const text = full.slice(offset, due)
        emit.emit({ type: 'text_append', subId, threadId: openId, itemId, offset, text })
        offset = due
        chars += text.length
        appends++
      }
      const at = new Date().toISOString()
      emit.append(thread, { type: 'item.completed', runId: 'run-' + openId, engineLocator: null,
        item: item(openId, 'run-' + openId, itemId, at, { type: 'assistant_message', messageId: itemId, text: full, streaming: false }) })
      answers++
      await frames(2)
      if (answers >= maxAnswers) running = false
    }
  })()
  return { done, stop: async () => { running = false; await done; return { answers, chars, appends, firstSeq, flushMs: FLUSH_MS } } }
}

it('counts main-thread long tasks while the open thread streams markdown answers', async () => {
  const tasks = longTaskRecorder()
  const stream = streamAnswers()
  const started = performance.now()
  await new Promise((r) => setTimeout(r, STREAM_SECONDS * 1000))
  const { answers, chars, appends, flushMs } = await stream.stop()
  const elapsed = performance.now() - started
  const long = tasks.stop()
  const longTaskShare = long.summary.totalMs / elapsed
  console.log('STREAM ' + JSON.stringify({ seconds: Math.round(elapsed / 100) / 10, flushMs, answers, chars, appends, domNodes: document.getElementsByTagName('*').length, longTaskShare: Math.round(longTaskShare * 100) / 100, longTasks: long.summary }))
  expect(answers).toBeGreaterThan(0)
  expect(longTaskShare).toBeLessThan(LONG_TASK_SHARE_BUDGET)
})

it('profiles which code the main thread runs while answers stream', async () => {
  const profile = await startProfile()
  const stream = streamAnswers()
  await new Promise((r) => setTimeout(r, 5000))
  const { chars, appends, flushMs } = await stream.stop()
  console.log('PROFILE ' + JSON.stringify({ seconds: 5, flushMs, chars, appends, profileSelfMs: await profile.stop() }))
  expect(appends).toBeGreaterThan(0)
})

/** Traces 5 s of streaming and checks the style/layout budgets. */
async function traceStreaming(label: string, ctx: { skip(): void }) {
  const trace = await startTrace()
  const stream = streamAnswers()
  await new Promise((r) => setTimeout(r, 5000))
  const { chars, appends, firstSeq, flushMs } = await stream.stop()
  const result = await trace.stop()
  // The page really streamed: the first answer of this trace reached the timeline (an idle page passes any share budget).
  expect(appends).toBeGreaterThan(0)
  expect(document.querySelector('[data-timeline="' + openId + '"]')?.textContent ?? '').toContain('Finding ' + (firstSeq + 1))
  const styleLayoutShare = (result.style.totalMs + result.layout.totalMs) / result.busyMs
  const legendForcedLayoutShare = result.layout.forcedByLegendListMs / result.busyMs
  const round = (x: number) => Math.round(x * 100) / 100
  console.log(label + ' ' + JSON.stringify({ seconds: 5, flushMs, chars, appends, domNodes: document.getElementsByTagName('*').length, styleLayoutShare: round(styleLayoutShare), legendForcedLayoutShare: round(legendForcedLayoutShare), ...result }))
  // Some Chromium builds (the CI headless shell) can hand back a trace with nothing on the renderer main thread: that
  // is a missing probe, not a page without layout. Skip then; whenever the trace recorded tasks, the budgets apply.
  if (result.mainEvents === 0) {
    console.log('TRACE-UNAVAILABLE ' + JSON.stringify({ traceEvents: result.traceEvents, rendererMains: result.rendererMains }))
    ctx.skip()
  }
  expect(result.layout.count).toBeGreaterThan(0)
  expect(styleLayoutShare).toBeLessThan(STYLE_LAYOUT_SHARE_BUDGET)
  expect(legendForcedLayoutShare).toBeLessThan(LEGEND_FORCED_LAYOUT_SHARE_BUDGET)
}

it('traces style and layout work on the main thread while answers stream', async (ctx) => {
  await traceStreaming('TRACE', ctx)
})

it('keeps each streamed update as cheap after a long session fills the timeline', async (ctx) => {
  const fill = streamAnswers({ charsPerSecond: 20_000, maxAnswers: LONG_SESSION_ANSWERS })
  await fill.done
  await frames(10)
  await traceStreaming('LONG', ctx)
})

it.skipIf(HEAP_MINUTES <= 0)('samples the renderer heap after collection while answers stream', async () => {
  const samples: Array<{ minute: number; heapMB: number }> = []
  await collectGarbage()
  samples.push({ minute: 0, heapMB: await heapUsed() })
  const stream = streamAnswers()
  const started = performance.now()
  const sampleEveryMs = 30_000
  for (let next = sampleEveryMs; next <= HEAP_MINUTES * 60_000; next += sampleEveryMs) {
    await new Promise((r) => setTimeout(r, Math.max(0, started + next - performance.now())))
    await collectGarbage()
    samples.push({ minute: Math.round(next / 6000) / 10, heapMB: await heapUsed() })
  }
  const { answers, chars } = await stream.stop()
  await frames(10)
  await collectGarbage()
  const after = await heapUsed()
  const domNodes = document.getElementsByTagName('*').length
  console.log('HEAP ' + JSON.stringify({ minutes: HEAP_MINUTES, answers, chars, samples, afterStopMB: after, domNodes }))
  expect(samples.length).toBeGreaterThan(1)
})

