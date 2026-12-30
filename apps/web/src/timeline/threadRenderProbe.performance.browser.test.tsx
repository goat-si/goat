import { readRenderCounts, resetRenderCounts } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it } from 'vitest'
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
import { frames } from '../test/mainThreadProbe'
import { quiet, rendererMetrics, delta, until } from '../test/ownerLoadProbe'

// Measure a loaded history with the same compiler and LegendList as the desktop thread view.
// Absolute times are diagnostic. Render counts catch work leaking into unrelated rows.
const id = OWNER_LONG_THREAD
const runId = 'live'
class BurstHost extends FakeHost {
  start() {
    const inputId = 'input1001'
    const thread = this.world.threads[id]!
    this.append(thread, { type: 'input.accepted', inputId, from: { kind: 'user' }, mode: 'followup', text: 'Check the latest cache key.', clientRequestId: inputId })
    this.append(thread, { type: 'run.started', runId, inputIds: [inputId], generation: 1, engineRef: null })
  }
  pushText(subId: string, offset: number, text: string) {
    this.emit({ type: 'text_append', threadId: id, subId, itemId: 'stream', offset, text })
  }
  completeCommand(i: number) {
    this.append(this.world.threads[id]!, {
      type: 'item.completed', runId, engineLocator: null,
      item: item(id, runId, 'cmd-' + i, new Date().toISOString(), { type: 'command_execution', input: 'pnpm test ' + i, output: 'Test passed', exitCode: 0 }),
    })
  }
}

async function burst(label: string, step: (i: number) => void) {
  await quiet()
  const before = await rendererMetrics()
  resetRenderCounts()
  const gaps: number[] = []
  let last = performance.now()
  for (let i = 0; i < 30; i++) {
    step(i)
    for (let j = 0; j < 2; j++) {
      await frames(1)
      const now = performance.now()
      gaps.push(now - last)
      last = now
    }
  }
  await frames(4)
  const costs = delta(before, await rendererMetrics())
  const counts = readRenderCounts()
  const renders = (name: string) => counts.byName.get(name) ?? 0
  gaps.sort((a, b) => a - b)
  const result = {
    ...costs, commits: counts.commits, renders: counts.total, p50: gaps[29], p95: gaps[56],
    userRows: renders('UserMessageRow'), navigation: renders('TimelineMinimapNavigationButton'),
    sidebarRows: renders('SidebarRowItem'), timeline: renders('ConversationTimeline'),
  }
  console.log('BURST', label, JSON.stringify(result))
  return result
}

let root: Root
let client: HostClient
const host = document.createElement('div')
beforeAll(() => preloadWorkspaceRoutes())
afterAll(() => { root?.unmount(); client?.close(); host.remove() })

it('keeps historical messages quiet during tool bursts on a 1,000-turn thread', async () => {
  await page.viewport(1440, 900)
  const fake = new BurstHost(withOwnerLoad(demoWorld(), { longTurns: 1000 }))
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: id, sidebarOpen: true }, null)
  host.style.cssText = 'width:1440px;height:900px'
  document.body.append(host)
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  const state = () => client.getSnapshot().state.threads[id]!
  const timeline = () => host.querySelector('[data-timeline="' + id + '"]')?.textContent ?? ''
  await until(() => timeline().includes('Turn 1000:'))
  await quiet()
  while (state().hasOlder) {
    const had = state().lines.length
    client.readOlder(id, 500)
    await until(() => state().lines.length > had && !state().pageReqId)
    await quiet(250)
  }
  // An older page can overlap the tail's folded digests. Count the actual turn inputs once.
  expect(state().lines.filter((line) => line.type === 'input.accepted')).toHaveLength(1000)
  fake.start()
  let offset = 0
  function push(word: string) {
    fake.pushText(state().subId!, offset, word)
    offset += word.length
  }
  push('Checking module 39. ')
  await until(() => timeline().includes('Checking module 39.'))
  await quiet()
  // A missing or renamed component in the counter must not look like a successful bailout.
  expect(readRenderCounts().byName.get('UserMessageRow')).toBeGreaterThan(0)
  const mounted = host.querySelectorAll('.messages-timeline-row-frame').length
  expect(mounted).toBeGreaterThan(0)
  expect(mounted).toBeLessThan(100)
  const remote = await burst('remote', (i) => fake.setCardContextUsage(ownerRemoteId(i % 3, i % 4), { usedTokens: 3000 + i }))
  // The client publishes cards in batches (CARD_PUBLISH_MS), so the last change can land after the burst's last frame.
  await until(() => client.getSnapshot().state.cards[threadKey(ownerRemoteId(2, 1), OWNER_PEERS[2])]?.contextUsage?.usedTokens === 3029)
  expect(remote.sidebarRows).toBeGreaterThan(0)
  for (let n = 0; n < 3; n++) await burst('stream' + n, (i) => push('Step ' + n + '.' + i + ' completes. '))
  await until(() => timeline().includes('Step 2.29 completes.'))
  const tools = await burst('tools', (i) => fake.completeCommand(i))
  await until(() => timeline().includes('Ran 30 commands'))
  if (import.meta.env.VITE_SHOTS === 'before' || import.meta.env.VITE_SHOTS === 'after') {
    await quiet()
    const still = document.createElement('style')
    still.textContent = '*,*::before,*::after{animation:none!important;transition:none!important} svg{rotate:none!important}'
    document.head.append(still)
    const html = document.documentElement
    const platform = html.dataset.platform
    const dark = html.classList.contains('dark')
    try {
      for (const target of ['web', 'darwin', 'linux', 'win32']) {
        html.dataset.platform = target
        for (const mode of ['light', 'dark']) {
          html.classList.toggle('dark', mode === 'dark')
          await frames(8)
          await page.screenshot({ path: `../../.vitest/${import.meta.env.VITE_SHOTS}-${target}-${mode}.png` })
        }
      }
    } finally {
      still.remove()
      html.classList.toggle('dark', dark)
      if (platform === undefined) delete html.dataset.platform
      else html.dataset.platform = platform
    }
  }
  expect(tools.userRows).toBeLessThan(30)
}, 120_000)
