// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): renderer CPU with no work running, at the owner's load. The
// owner-load world with every thread settled (150 local + 36 relayed cards, nothing running), the threads screen with a
// settled thread open, then nothing happens for VITE_GOAT2_PERF_IDLE_SECONDS (default 10; the lane's run 60). Main-thread
// time comes from Chromium's Performance domain; timers and animation frames are counted by wrapping them before the app
// loads; a CPU profile names what woke. The desktop process side (Electron + host) is scripts/desktop-idle-cpu.sh.
const wakes = { timeout: 0, interval: 0, raf: 0 }
{
  const st = window.setTimeout.bind(window)
  const si = window.setInterval.bind(window)
  const raf = window.requestAnimationFrame.bind(window)
  window.setTimeout = ((fn: TimerHandler, ms?: number, ...a: unknown[]) => st(typeof fn === 'function' ? (...x: unknown[]) => { wakes.timeout++; return (fn as (...y: unknown[]) => unknown)(...x) } : fn, ms, ...a)) as typeof window.setTimeout
  window.setInterval = ((fn: TimerHandler, ms?: number, ...a: unknown[]) => si(typeof fn === 'function' ? (...x: unknown[]) => { wakes.interval++; return (fn as (...y: unknown[]) => unknown)(...x) } : fn, ms, ...a)) as typeof window.setInterval
  window.requestAnimationFrame = ((cb: FrameRequestCallback) => raf((t) => { wakes.raf++; cb(t) })) as typeof window.requestAnimationFrame
}
import '../app.css'
import '../index.css'
import '../lift-entry.css'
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
import { withOwnerLoad } from '../test/demoOwnerLoad'
import { wireFrames } from '../test/demoPerfSubagents'
import { UiStore } from '../ui-state/uiState'
import { startProfile } from '../test/mainThreadProbe'
import { delta, rendererMetrics } from '../test/ownerLoadProbe'

const env = import.meta.env as Record<string, string | undefined>
const SECONDS = Number(env.VITE_GOAT2_PERF_IDLE_SECONDS ?? 10)
vi.setConfig({ testTimeout: (SECONDS + 120) * 1000 })

let client: HostClient
let root: Root
let host: HTMLDivElement
let openId = ''

beforeAll(async () => {
  await page.viewport(1440, 900)
  const world = withOwnerLoad(demoWorld(), { running: false, longTurns: 50 })
  // Nothing runs: the demo world's own running threads and live tool rows end too.
  for (const t of Object.values(world.threads)) {
    if (t.card.status === 'running' || t.card.status === 'queued') t.card = { ...t.card, status: 'idle', settledAt: t.card.updatedAt }
    delete (t as { running?: unknown }).running
  }
  openId = 'owner-thread-1'
  const fake = new FakeHost(world)
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: openId, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await vi.waitFor(() => expect(document.querySelector('[data-timeline="' + openId + '"]')).not.toBeNull(), { timeout: 30000 })
  await new Promise((r) => setTimeout(r, 5000))
}, 60_000)

afterAll(() => { root.unmount(); client.close(); host.remove() })

it('stays idle when no work runs', async () => {
  expect(Object.values(client.getSnapshot().state.cards).filter((c) => c.status === 'running')).toHaveLength(0)
  const before = await rendererMetrics()
  const w0 = { ...wakes }
  const profile = await startProfile(1000, /./)
  const start = performance.now()
  await new Promise((r) => setTimeout(r, SECONDS * 1000))
  const elapsed = performance.now() - start
  const after = await rendererMetrics()
  const prof = await profile.stop()
  const d = delta(before, after)
  const perSecond = (n: number) => Math.round(n / (elapsed / 1000) * 10) / 10
  const rates = { timeouts: perSecond(wakes.timeout - w0.timeout), intervals: perSecond(wakes.interval - w0.interval), frames: perSecond(wakes.raf - w0.raf) }
  console.log('Q5 IDLE ' + JSON.stringify({ seconds: Math.round(elapsed / 1000), cpuPercent: Math.round(d.taskMs / elapsed * 1000) / 10, ...d,
    timeoutsPerSecond: rates.timeouts, intervalsPerSecond: rates.intervals, framesPerSecond: rates.frames,
    cards: Object.keys(client.getSnapshot().state.cards).length, elements: document.getElementsByTagName('*').length }) + '\n  top: ' + prof.top.join(' ; ') + '\n  callers: ' + (prof.callers ?? []).join(' ; '))
  // A frame loop runs at 60 or more a second and a poll at one or more. An idle view measured 0, 0 and 0.1.
  expect(rates.frames).toBeLessThan(1)
  expect(rates.intervals).toBeLessThan(1)
  expect(rates.timeouts).toBeLessThan(2)
})

