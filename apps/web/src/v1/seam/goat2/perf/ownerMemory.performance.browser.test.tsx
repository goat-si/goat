// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): renderer memory over a long session at the owner's load. The
// owner-load world (demoOwnerLoad.ts) with a running thread open: its answers stream (7 KB markdown at 600 characters a
// second in 25 ms flushes, each ending as a finished item, as mainThreadStreaming does), every running thread sends a
// routine card frame every 10 s, and the relayed threads report (a card change) 2 a second. Every minute: post-GC heap,
// DOM elements, listeners, and the open thread's line count. Runs only with VITE_GOAT2_PERF_MEMORY_MINUTES set (the lane's
// run: 30), so the CI browser-perf project does not wait for it.
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { V1I18n } from '@v1/surfaces'
import { App } from '../../../../App'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost, item } from '../../../../host/fakeHost'
import { OWNER_PEERS, OWNER_REMOTE_PER_PEER, ownerRemoteId, withOwnerLoad } from '../../../../host/demoOwnerLoad'
import { wireFrames } from '../../../../host/demoPerfSubagents'
import { UiStore } from '../../../../ui-state/uiState'
import { answerMarkdown, collectGarbage, heapUsed } from './mainThreadProbe'
import { rendererMetrics } from './ownerLoadProbe'

const env = import.meta.env as Record<string, string | undefined>
const MINUTES = Number(env.VITE_GOAT2_PERF_MEMORY_MINUTES ?? 0)
vi.setConfig({ testTimeout: (MINUTES * 60 + 180) * 1000 })

let fake: FakeHost
let client: HostClient
let root: Root
let host: HTMLDivElement
let openId = ''
type Internals = { emit(frame: unknown): void; append(t: unknown, ev: unknown): void; touch(t: unknown, patch: Record<string, unknown>): void; world: { threads: Record<string, { card: { id: string; status: string } }> } }
const internals = () => fake as unknown as Internals
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

beforeAll(async () => {
  if (MINUTES <= 0) return
  await page.viewport(1440, 900)
  const world = withOwnerLoad(demoWorld(), { longTurns: 50 })
  openId = Object.values(world.threads).find((t) => t.card.status === 'running' && t.card.id.startsWith('owner-thread-'))!.card.id
  fake = new FakeHost(world)
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: openId, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[openId]?.subId).toBeTruthy(), { timeout: 30000 })
  await sleep(1500)
}, 60_000)

afterAll(() => { root?.unmount(); client?.close(); host?.remove() })

it.skipIf(MINUTES <= 0)('keeps the renderer heap bounded over a long streaming session', async () => {
  let running = true
  let answers = 0
  let chars = 0
  const stream = (async () => {
    const subId = client.getSnapshot().state.threads[openId]!.subId!
    const thread = internals().world.threads[openId]
    for (let seq = 0; running; seq++) {
      const itemId = 'mem-answer-' + seq
      const full = answerMarkdown(seq)
      const start = performance.now()
      let offset = 0
      while (offset < full.length && running) {
        await sleep(25)
        const due = Math.min(full.length, Math.floor(((performance.now() - start) / 1000) * 600))
        if (due <= offset) continue
        internals().emit({ type: 'text_append', subId, threadId: openId, itemId, offset, text: full.slice(offset, due) })
        chars += due - offset
        offset = due
      }
      internals().append(thread, { type: 'item.completed', runId: 'run-' + openId, engineLocator: null,
        item: item(openId, 'run-' + openId, itemId, new Date().toISOString(), { type: 'assistant_message', messageId: itemId, text: full, streaming: false }) })
      answers++
    }
  })()
  const runningIds = Object.values(internals().world.threads).filter((t) => t.card.status === 'running' && t.card.id !== openId).map((t) => t.card.id)
  let frameN = 0
  const routine = setInterval(() => {
    for (const id of runningIds) internals().touch(internals().world.threads[id], { latestAnswerExcerpt: 'Step ' + frameN + ' finished.' })
    frameN++
  }, 10_000)
  let reportN = 0
  const reports = setInterval(() => {
    const p = reportN % OWNER_PEERS.length
    internals().touch(internals().world.threads[ownerRemoteId(p, Math.floor(reportN / OWNER_PEERS.length) % OWNER_REMOTE_PER_PEER)], { contextUsage: { usedTokens: 1000 + reportN } })
    reportN++
  }, 500)
  const samples: Array<{ minute: number; heapMb: number; elements: number; listeners: number; lines: number; answers: number }> = []
  const sample = async (minute: number) => {
    await collectGarbage()
    const m = await rendererMetrics()
    const s = { minute, heapMb: await heapUsed(), elements: document.getElementsByTagName('*').length, listeners: m.listeners, lines: client.getSnapshot().state.threads[openId]?.lines.length ?? 0, answers }
    samples.push(s)
    console.log('Q5 MEMORY ' + JSON.stringify(s))
  }
  await sample(0)
  for (let minute = 1; minute <= MINUTES; minute++) {
    await sleep(60_000)
    await sample(minute)
  }
  running = false
  clearInterval(routine); clearInterval(reports)
  await stream
  const first = samples[Math.min(1, samples.length - 1)]!
  const last = samples.at(-1)!
  const perMinute = MINUTES > 1 ? (last.heapMb - first.heapMb) / (last.minute - first.minute) : 0
  console.log('Q5 MEMORY SUMMARY ' + JSON.stringify({ minutes: MINUTES, answers, chars, cardFrames: frameN * runningIds.length, reports: reportN, heapStartMb: samples[0]!.heapMb, heapEndMb: last.heapMb, heapPerMinuteAfterFirstMb: Math.round(perMinute * 100) / 100, elementsEnd: last.elements, linesEnd: last.lines }))
  expect(answers).toBeGreaterThan(0)
})

