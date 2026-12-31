import { readRenderCounts, resetRenderCounts } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost } from '../host/fakeHost'
import { OWNER_LONG_THREAD, withOwnerLoad } from '../test/demoOwnerLoad'
import { wireFrames } from '../test/demoPerfSubagents'
import { UiStore } from '../ui-state/uiState'
import { frames } from '../test/mainThreadProbe'
import { quiet, until } from '../test/ownerLoadProbe'

vi.setConfig({ testTimeout: 60_000 })
let root: Root | undefined
let client: HostClient | undefined
let host: HTMLDivElement | undefined
afterAll(() => { root?.unmount(); client?.close(); host?.remove() })

it('scroll updates minimap without rendering the timeline parent', async () => {
  await page.viewport(1440, 900)
  const fake = new FakeHost(withOwnerLoad(demoWorld()))
  client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: OWNER_LONG_THREAD, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await until(() => document.querySelectorAll('[data-minimap-strip]').length >= 2)
  for (let pageNo = 0; pageNo < 3; pageNo++) {
    const had = client.getSnapshot().state.threads[OWNER_LONG_THREAD]!.lines.length
    client.readOlder(OWNER_LONG_THREAD, 500)
    await until(() => (client!.getSnapshot().state.threads[OWNER_LONG_THREAD]?.lines.length ?? 0) > had && !client!.getSnapshot().state.threads[OWNER_LONG_THREAD]?.pageReqId)
  }
  await until(() => document.querySelectorAll('[data-minimap-strip]').length > 10)
  await quiet()
  const scroller = document.querySelector('.messages-timeline-scroll') as HTMLElement
  const stripState = () => [...document.querySelectorAll('[data-minimap-strip]')].map((x) => x.getAttribute('data-in-view')).join(',')
  const start = stripState()
  resetRenderCounts()
  for (let i = 0; i < 60; i++) { scroller.scrollTop -= 300; await frames(1) }
  await frames(4)
  await quiet()
  expect(stripState()).not.toBe(start)
  expect(scroller.scrollTop).toBeLessThan(scroller.scrollHeight - scroller.clientHeight - 1)
  const next = document.querySelector<HTMLButtonElement>('[aria-label="Next turn"]')!
  expect(next.disabled).toBe(false)
  const counts = readRenderCounts()
  expect(counts.byName.get('ConversationTimeline') ?? 0).toBeLessThan(10)
  // Both controls are enabled in the middle. Capture the current target through
  // the rail's focus label, then scroll further without changing availability.
  const rail = document.querySelector<HTMLButtonElement>('[aria-label^="Jump to message:"]')!
  const visible = () => document.querySelector('[data-minimap-strip]')?.checkVisibility({ opacityProperty: true })
  expect(visible()).toBe(false)
  rail.focus(); await frames(2)
  await until(() => visible() === true)
  const beforeLabel = rail.getAttribute('aria-label')
  rail.blur(); await frames(2); await quiet()
  resetRenderCounts()
  for (let i = 0; i < 8; i++) { scroller.scrollTop -= 300; await frames(1) }
  await frames(4); await quiet()
  expect(next.disabled).toBe(false)
  expect(document.querySelector<HTMLButtonElement>('[aria-label="Previous turn"]')!.disabled).toBe(false)
  expect(readRenderCounts().byName.get('TimelineMinimap') ?? 0).toBe(0)
  rail.focus(); await frames(2)
  const currentLabel = rail.getAttribute('aria-label') ?? ''
  expect(currentLabel).not.toBe(beforeLabel)
  const turn = Number(currentLabel.match(/Step (\d+):/)?.[1])
  expect(Number.isFinite(turn)).toBe(true)
  rail.blur()
  next.click()
  await until(() => [...document.querySelectorAll('[data-timeline-row-kind="message"]')].some((row) => row.textContent?.includes(`Step ${turn + 1}:`)))
  scroller.scrollTop = scroller.scrollHeight
  await until(() => next.disabled)

  ui.set({ mode: 'settings', settingsPath: '/settings/appearance' })
  const toggle = () => document.querySelector<HTMLElement>('[role="switch"][aria-label="Always show message minimap"]')
  await until(() => toggle()?.getAttribute('aria-checked') === 'false')
  toggle()!.click()
  await until(() => toggle()?.getAttribute('aria-checked') === 'true')
  ui.set({ mode: 'threads' })
  await until(() => visible() === true)
})
