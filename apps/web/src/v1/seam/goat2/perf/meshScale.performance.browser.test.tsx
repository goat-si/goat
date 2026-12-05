// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): mesh-30's renderer misses in the browser harness. 10,000
// relayed cards on 30 machines (demoMeshLoad.ts, the world of crates/goat2-parity/src/mesh30/world.rs) behind the
// WebSocket-like frame decode (wireFrames), the threads screen with no thread open. Measures boot, 5 s of churn at 500
// card changes a second in 16 ms batches (long tasks, main thread, renders), and an epoch reset (cards_reset and all
// 10,000 cards again) until React is quiet. mesh-30 gates (docs/parity/mesh-30.md): no long task while cards churn,
// the reset on screen in 50 ms; measured on the real fake host: 31-59 long tasks a phase, reset 3,549 ms.
import { readRenderCounts, resetRenderCounts, topRenders } from '../../../../test/reactRenderCounter'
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
import { FakeHost } from '../../../../host/fakeHost'
import { MESH_CARDS, meshChurn, withMeshLoad } from '../../../../host/demoMeshLoad'
import { wireFrames } from '../../../../host/demoPerfSubagents'
import { UiStore } from '../../../../ui-state/uiState'
import { longTaskRecorder, startProfile } from './mainThreadProbe'
import { delta, quiet, rendererMetrics, until } from './ownerLoadProbe'

vi.setConfig({ testTimeout: 240_000 })
const env = import.meta.env as Record<string, string | undefined>
const PROFILE = env.VITE_GOAT2_PERF_PROFILE === '1'

let fake: FakeHost
let client: HostClient
let root: Root
let host: HTMLDivElement
const meshCards = () => Object.values(client.getSnapshot().state.cards).filter((c) => c.machine).length

beforeAll(async () => {
  await page.viewport(1440, 900)
  fake = new FakeHost(withMeshLoad(demoWorld()))
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
}, 60_000)

afterAll(() => { root?.unmount(); client.close(); host.remove() })

it('boots on 10,000 relayed cards', async () => {
  resetRenderCounts()
  const tasks = longTaskRecorder()
  const before = await rendererMetrics()
  const start = performance.now()
  root = createRoot(host)
  const ui = new UiStore({ mode: 'threads', threadId: null, sidebarOpen: true }, null)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await until(() => meshCards() === MESH_CARDS && document.querySelectorAll('[data-testid="sidebar-row-card"]').length > 5, 60_000)
  const shown = performance.now() - start
  await quiet(500, 60_000)
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  console.log('Q5 MESH BOOT ' + JSON.stringify({ shownMs: Math.round(shown), settledMs: Math.round(performance.now() - start), commits: counts.commits, renders: counts.total, ...delta(before, after), rows: document.querySelectorAll('[data-testid="sidebar-row-card"]').length, longTasks: tasks.stop().summary }) + ' | ' + topRenders(counts, 10))
})

it('keeps up with 500 card changes a second', async () => {
  await quiet(500, 60_000)
  resetRenderCounts()
  const tasks = longTaskRecorder()
  const profile = PROFILE ? await startProfile(500, /./) : null
  const before = await rendererMetrics()
  const stop = meshChurn(fake)
  await new Promise((r) => setTimeout(r, 5000))
  const sent = stop()
  await quiet(500, 60_000)
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  const long = tasks.stop().summary
  console.log('Q5 MESH CHURN ' + JSON.stringify({ sent, commits: counts.commits, renders: counts.total, ...delta(before, after), longTasks: long }) + ' | ' + topRenders(counts, 10))
  if (profile) console.log('Q5 MESH CHURN PROFILE ' + JSON.stringify(await profile.stop()))
  expect(sent).toBeGreaterThan(2000)
})

it('renders an epoch reset of all 10,000 cards', async () => {
  await quiet(500, 60_000)
  const internals = fake as unknown as { world: { epoch: string } }
  fake.drop()
  await until(() => client.getSnapshot().connection !== 'open', 10_000)
  internals.world.epoch = 'mesh-epoch-2'
  resetRenderCounts()
  const tasks = longTaskRecorder()
  const profile = PROFILE ? await startProfile(500, /./) : null
  const before = await rendererMetrics()
  const start = performance.now()
  fake.reconnect()
  await until(() => client.getSnapshot().state.cardsCaughtUp && client.getSnapshot().state.cardCursor?.epoch === 'mesh-epoch-2', 60_000)
  const caughtUp = performance.now() - start
  await quiet(300, 60_000)
  const settled = performance.now() - start
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  console.log('Q5 MESH RESET ' + JSON.stringify({ caughtUpMs: Math.round(caughtUp), settledMs: Math.round(settled), cards: meshCards(), commits: counts.commits, renders: counts.total, ...delta(before, after), longTasks: tasks.stop().summary }) + ' | ' + topRenders(counts, 10))
  if (profile) console.log('Q5 MESH RESET PROFILE ' + JSON.stringify(await profile.stop()))
  expect(meshCards()).toBe(MESH_CARDS)
})

