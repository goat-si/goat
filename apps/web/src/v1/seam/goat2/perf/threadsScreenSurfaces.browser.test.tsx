// PERF-P0-04 (docs/lanes/goat2_perf_renderer.md): what the threads screen asks the compositor for at the profiled load
// (PRD Part 11: 140 thread cards, 11 running), with the open running thread streaming text. Headless Chromium on Linux
// counts compositing layers (CDP LayerTree), will-change and backdrop-filter elements and running animations; the macOS
// IOSurface count the PRD row names needs a Mac and is not measured here.
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { cdp, page } from 'vitest/browser'
import { V1I18n } from '@v1/surfaces'
import { App } from '../../../../App'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost } from '../../../../host/fakeHost'
import { withPerfThreads } from '../../../../host/demoPerfThreads'
import { UiStore } from '../../../../ui-state/uiState'

const frames = (n: number) => new Promise<void>((resolve) => { const step = (k: number) => k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1)); step(n) })

function describeElement(el: Element): string {
  const slot = el.getAttribute('data-slot')
  const testId = el.getAttribute('data-testid')
  const cls = typeof el.className === 'string' ? el.className.split(/\s+/).filter((c) => /spin|pulse|shine|focus|animate|glass|composer/.test(c)).slice(0, 2).join('.') : ''
  return el.tagName.toLowerCase() + (slot ? '[slot=' + slot + ']' : '') + (testId ? '[' + testId + ']' : '') + (cls ? '.' + cls : '')
}

function surfaces() {
  const all = [...document.querySelectorAll<HTMLElement>('body *')]
  const willChange: string[] = []
  const willChangeButtons: string[] = []
  const backdrop: string[] = []
  for (const el of all) {
    const s = getComputedStyle(el)
    if (s.willChange !== 'auto') (el.tagName === 'BUTTON' ? willChangeButtons : willChange).push(describeElement(el) + ':' + s.willChange)
    for (const pseudo of [null, '::before', '::after'] as const) {
      const ps = pseudo === null ? s : getComputedStyle(el, pseudo)
      if (ps.backdropFilter && ps.backdropFilter !== 'none') backdrop.push(describeElement(el) + (pseudo ?? ''))
    }
  }
  const running = document.getAnimations().filter((a) => a.playState === 'running')
  const hidden = running.filter((a) => {
    const target = (a.effect as KeyframeEffect | null)?.target
    if (!(target instanceof Element)) return false
    const r = target.getBoundingClientRect()
    return !target.checkVisibility({ visibilityProperty: true, opacityProperty: true }) || r.width === 0 || r.height === 0 || r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth
  })
  const name = (a: Animation) => ((a as CSSAnimation).animationName ?? 'transition') + '@' + describeElement((a.effect as KeyframeEffect).target as Element)
  return { elements: all.length, willChange, willChangeButtons, backdrop, running: running.map(name), hidden: hidden.map(name) }
}

async function layers(): Promise<number> {
  const session = cdp()
  let seen = -1
  const listener = (e: { layers?: unknown[] }) => { if (e.layers) seen = e.layers.length }
  session.on('LayerTree.layerTreeDidChange', listener)
  await session.send('LayerTree.enable')
  for (let i = 0; i < 60 && seen < 0; i++) await frames(1)
  await frames(2)
  session.off('LayerTree.layerTreeDidChange', listener)
  await session.send('LayerTree.disable')
  return seen
}

async function withStyle<T>(css: string, run: () => Promise<T>): Promise<T> {
  const style = document.createElement('style')
  style.textContent = css
  document.head.append(style)
  await frames(3)
  try { return await run() } finally { style.remove(); await frames(3) }
}

let fake: FakeHost
let client: HostClient
let root: Root
let host: HTMLDivElement
let openId = ''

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
  await new Promise((r) => setTimeout(r, 500))
}, 60000)

afterAll(() => { root.unmount(); client.close(); host.remove() })

it('measures compositor work on the threads screen while the open thread streams', async () => {
  const idle = surfaces()
  const idleLayers = await layers()
  const subId = client.getSnapshot().state.threads[openId]!.subId!
  let offset = 0
  let streaming = true
  const emit = (fake as unknown as { emit(frame: unknown): void })
  const stream = (async () => {
    while (streaming) {
      const text = 'Streaming answer text, word ' + offset + '. '
      emit.emit({ type: 'text_append', subId, threadId: openId, itemId: 'perf-stream', offset, text })
      offset += text.length
      await frames(1)
    }
  })()
  await frames(20)
  expect(client.getSnapshot().state.threads[openId]?.streaming['perf-stream']?.length ?? 0).toBeGreaterThan(0)
  const during = surfaces()
  const streamLayers = await layers()
  const noButtonWillChange = await withStyle('button { will-change: auto !important; }', layers)
  const noBackdrop = await withStyle('*, *::before, *::after { -webkit-backdrop-filter: none !important; backdrop-filter: none !important; }', layers)
  streaming = false
  await stream
  console.log('SURFACES idle: ' + JSON.stringify({ ...idle, layers: idleLayers }))
  console.log('SURFACES streaming: ' + JSON.stringify({ ...during, layers: streamLayers, layersWithoutButtonWillChange: noButtonWillChange, layersWithoutBackdrop: noBackdrop }))
  expect(idleLayers).toBeGreaterThan(0)
  // goat2 eae221da8: 6 enabled Buttons on this screen held will-change: scale all the time (v1 button.tsx), 9 of the 31
  // compositing layers while streaming (31 -> 22 without it). The press animation needs no standing layer.
  expect(during.willChangeButtons).toEqual([])
  // Nothing animates where it cannot be seen (v1 visibleAnimation pauses off-screen and hidden-window spinners).
  expect(during.hidden).toEqual([])
})

