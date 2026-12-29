// PERF-P0-04 (docs/lanes/goat2_perf_renderer.md): what the threads screen asks the compositor for at the profiled load
// (PRD Part 11: 140 thread cards, 11 running), with the open running thread streaming text. Headless Chromium on Linux
// counts compositing layers (CDP LayerTree), will-change and backdrop-filter elements and running animations; the macOS
// IOSurface count the PRD row names needs a Mac and is not measured here.
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { preloadWorkspaceRoutes } from '../app/workspaceRoutes.tsx'
import { cdp, page, userEvent } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost } from '../host/fakeHost'
import { withPerfThreads } from '../host/demoPerfThreads'
import { UiStore } from '../ui-state/uiState'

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
    // A fade-in that has not started yet (its own first keyframe at opacity 0) does not hide its target; any other
    // transparent target, and a transparent ancestor, still do.
    const keyframes = (a.effect as KeyframeEffect).getKeyframes()
    const startingFadeIn = keyframes.length > 1 && Number(keyframes[0]!.opacity) === 0 && Number(keyframes.at(-1)!.opacity) > 0 && (a.pending || Number(a.currentTime) === 0)
    const seen = startingFadeIn
      ? target.checkVisibility({ visibilityProperty: true }) && (target.parentElement?.checkVisibility({ visibilityProperty: true, opacityProperty: true }) ?? true)
      : target.checkVisibility({ visibilityProperty: true, opacityProperty: true })
    return !seen || r.width === 0 || r.height === 0 || r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth
  })
  const name = (a: Animation) => ((a as CSSAnimation).animationName ?? 'transition') + '@' + describeElement((a.effect as KeyframeEffect).target as Element)
  // An opacity below 1 on an ancestor of a running (composited) animation makes the compositor draw that whole subtree
  // through an offscreen surface every frame (PERF-P0-04: the dimmed working rows' spinners, 20 IOSurfaces on macOS).
  const translucentOverAnimation = new Set<string>()
  for (const a of running) {
    const target = (a.effect as KeyframeEffect | null)?.target
    for (let el = target instanceof Element ? target.parentElement : null; el && el !== document.body; el = el.parentElement) {
      if (Number(getComputedStyle(el).opacity) < 1) translucentOverAnimation.add(describeElement(el) + ' over ' + name(a))
    }
  }
  const revealing = running.filter((a) => (a as CSSAnimation).animationName === 'goat-word-reveal' && Number(a.currentTime) > 0).length
  return { elements: all.length, willChange, willChangeButtons, backdrop, running: running.map(name), hidden: hidden.map(name), revealing, translucentOverAnimation: [...translucentOverAnimation] }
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
  // Streamed words fade in while text keeps arriving: #5181 replaced every word span on each append, so each fade
  // restarted at opacity 0 and the newest words stayed invisible for as long as the thread streamed.
  expect(during.revealing).toBeGreaterThan(0)
  // goat2 124cbe6f24: the 5 receding working rows (v1 opacity-70 on the whole row) held a running spinner each.
  expect(during.translucentOverAnimation).toEqual([])
})

// P4-E: the inline thread details card floats over the timeline, so Chrome gives its scroll viewport its own
// composited scroller (3 layers, 4-5 GPU shared images on macOS Metal) even when nothing in it overflows. Idle, the
// viewport does not scroll; once its content overflows (Base UI data-has-overflow-y) it scrolls as before.
it('the thread details card scrolls only while its content overflows', async () => {
  const viewport = () => document.querySelector<HTMLElement>('[data-thread-details-panel="inline"] [data-slot=scroll-area-viewport]')!
  await vi.waitFor(() => expect(viewport()).not.toBeNull())
  expect(viewport().hasAttribute('data-has-overflow-y')).toBe(false)
  expect(getComputedStyle(viewport()).overflowY).toBe('hidden')
  const filler = document.createElement('div')
  filler.style.height = '3000px'
  ;(viewport().firstElementChild ?? viewport()).append(filler)
  try {
    await vi.waitFor(() => expect(viewport().hasAttribute('data-has-overflow-y')).toBe(true))
    expect(getComputedStyle(viewport()).overflowY).not.toBe('hidden')
    viewport().scrollTop = 20
    expect(viewport().scrollTop).toBeGreaterThan(0)
  } finally {
    filler.remove()
  }
  await vi.waitFor(() => expect(getComputedStyle(viewport()).overflowY).toBe('hidden'))
})

/** Decodes a PNG screenshot into RGBA pixels. */
async function pixels(base64: string): Promise<ImageData> {
  const img = new Image()
  img.src = 'data:image/png;base64,' + base64
  await img.decode()
  const canvas = document.createElement('canvas')
  canvas.width = img.naturalWidth; canvas.height = img.naturalHeight
  const ctx = canvas.getContext('2d')!
  ctx.drawImage(img, 0, 0)
  return ctx.getImageData(0, 0, canvas.width, canvas.height)
}

// PERF-P0-04 (docs/parity/sidebar-row-recede.md): a running row steps back in weight and ink, never in opacity, so no
// group opacity sits over its spinner and every line stays readable (DESIGN.md §8.1).
it('draws a running row in quiet ink without opacity and brings it to full ink on hover', async () => {
  const running = [...document.querySelectorAll<HTMLElement>('[data-testid="sidebar-row-card"][data-row-status="running"]:not([aria-current="page"])')]
  expect(running.length).toBeGreaterThan(0)
  const row = running[0]!
  const title = row.querySelector<HTMLElement>('span[dir]')!
  // The ink a class draws inside this row (the sidebar's own theme and contrast setting included).
  const ink = (className: string) => { const probe = document.createElement('i'); probe.className = className; row.append(probe); const color = getComputedStyle(probe).color; probe.remove(); return color }
  expect(getComputedStyle(title).fontWeight).toBe('400')
  for (let el: HTMLElement | null = title; el && el !== row.parentElement; el = el.parentElement) expect(getComputedStyle(el).opacity).toBe('1')
  expect(getComputedStyle(title).color).toBe(ink('text-muted-foreground'))
  expect(getComputedStyle(title).color).not.toBe(ink('text-foreground'))
  await userEvent.hover(row)
  await vi.waitFor(() => expect(getComputedStyle(title).color).toBe(ink('text-foreground')))
  await userEvent.unhover(row)
})

const sidebarSpinners = () => [...document.querySelectorAll<SVGSVGElement>('[data-testid="sidebar-row-card"] svg[data-sidebar-spinner]')]

// PERF-P0-04 + INV-08: one shared timer turns every visible spinner through its inline rotate in discrete 80 ms steps
// (12 x 30 deg = 960 ms full rotation, 12.5 Hz) in one shared phase, without a compositor animation.
it('turns the working rows spinners in shared steps without a compositor animation', async () => {
  const spinners = sidebarSpinners()
  expect(spinners.length).toBeGreaterThan(1)
  for (const svg of spinners) expect(svg.getAnimations()).toEqual([])
  const angles = () => sidebarSpinners().filter((svg) => svg.getBoundingClientRect().bottom <= innerHeight).map((svg) => svg.style.rotate)
  await vi.waitFor(() => expect(angles()[0]).toMatch(/deg$/))
  const first = angles()
  expect(new Set(first).size).toBe(1)
  await vi.waitFor(() => expect(angles()[0]).not.toBe(first[0]), { timeout: 1000, interval: 20 })
  expect(new Set(angles()).size).toBe(1)
  const step = Number.parseFloat(angles()[0]!)
  expect(step % 30).toBe(0)
  // A spinner that leaves the screen stops turning: while the first spinner (kept on screen) steps on twice, the
  // others, hidden, keep the angle they had.
  const [control, ...rest] = spinners
  const rows = rest.map((svg) => svg.closest<HTMLElement>('[data-testid="sidebar-row-card"]')!).filter((row) => !row.contains(control!))
  for (const row of rows) row.style.setProperty('display', 'none')
  try {
    const hidden = rest.filter((svg) => rows.some((row) => row.contains(svg)))
    expect(hidden.length).toBeGreaterThan(0)
    await frames(3)
    const heldAt = control!.style.rotate
    await vi.waitFor(() => expect(control!.style.rotate).not.toBe(heldAt), { timeout: 1000, interval: 20 })
    const held = hidden.map((svg) => svg.style.rotate)
    const next = control!.style.rotate
    await vi.waitFor(() => expect(control!.style.rotate).not.toBe(next), { timeout: 1000, interval: 20 })
    expect(hidden.map((svg) => svg.style.rotate)).toEqual(held)
  } finally {
    for (const row of rows) row.style.removeProperty('display')
  }
})

// PERF-P0-04: the timeline's 40px bottom fade was a mask on its composited scroller, which made Chromium draw the whole
// timeline through an offscreen surface (2 layers, 6 GPU shared images on macOS Metal). It is now a gradient to the
// timeline's own background over the viewport: on that opaque background it draws the mask's pixels.
// #6317: the fade is drawn only while more of the conversation sits below (V1ThreadTimeline's data-timeline-more-below).
// This short demo thread fits its viewport, so the comparison turns the fade on itself to compare it with the mask.
for (const scheme of ['light', 'dark'] as const) {
  it('draws the timeline bottom fade as the mask drew it (' + scheme + ')', async () => {
    const scroller = document.querySelector<HTMLElement>('[data-goat2-timeline-root] .messages-timeline-scroll')!
    expect(getComputedStyle(scroller).maskImage).toBe('none')
    const timelineRoot = scroller.closest<HTMLElement>('[data-goat2-timeline-root]')!
    expect(getComputedStyle(scroller.parentElement!, '::after').content, 'no fade with nothing below').toBe('none')
    timelineRoot.setAttribute('data-timeline-more-below', '')
    expect(getComputedStyle(scroller.parentElement!, '::after').content).not.toBe('none')
    const root = document.documentElement
    const wasDark = root.classList.contains('dark')
    // Animations in the timeline (the working row's shimmer), pseudo-elements, and theme transitions would move
    // between the two captures.
    const still = document.createElement('style')
    still.textContent = 'html, html *, html *::before, html *::after { animation: none !important; transition: none !important; }'
    document.head.append(still)
    root.classList.toggle('dark', scheme === 'dark')
    // V1ThreadTimeline owns data-timeline-more-below; if a background tick re-renders the running thread between
    // setAttribute and the overlay screenshot, React strips the attribute and drops ::after while the mask still fades.
    const keepMoreBelow = new MutationObserver(() => {
      if (!timelineRoot.hasAttribute('data-timeline-more-below')) timelineRoot.setAttribute('data-timeline-more-below', '')
    })
    keepMoreBelow.observe(timelineRoot, { attributes: true, attributeFilter: ['data-timeline-more-below'] })
    const viewport = scroller.parentElement!
    const box = viewport.getBoundingClientRect()
    const band = document.createElement('div')
    band.style.cssText = 'position:fixed;pointer-events:none;left:' + box.left + 'px;top:' + (box.bottom - 120) + 'px;width:' + box.width + 'px;height:120px'
    document.body.append(band)
    const shot = async () => { await frames(3); return pixels((await page.screenshot({ element: page.elementLocator(band), base64: true, save: false })) as unknown as string) }
    try {
      const overlay = await shot()
      expect(timelineRoot.hasAttribute('data-timeline-more-below'), 'more-below stayed on for overlay shot').toBe(true)
      const mask = document.createElement('style')
      mask.textContent = '[data-v1] [data-goat2-timeline-root] .messages-timeline-scroll { -webkit-mask-image: linear-gradient(to bottom, black 0%, black calc(100% - 40px), transparent 100%) !important; mask-image: linear-gradient(to bottom, black 0%, black calc(100% - 40px), transparent 100%) !important; } [data-v1] [data-goat2-timeline-root] [data-assistant-citation-viewport]::after { display: none !important; }'
      document.head.append(mask)
      const masked = await shot()
      mask.remove()
      expect([overlay.width, overlay.height]).toEqual([masked.width, masked.height])
      let worst = 0
      let differing = 0
      for (let i = 0; i < overlay.data.length; i += 4) {
        let d = 0
        for (let c = 0; c < 3; c++) d = Math.max(d, Math.abs(overlay.data[i + c]! - masked.data[i + c]!))
        if (d > 0) differing++
        worst = Math.max(worst, d)
      }
      console.log('FADE ' + scheme + ' ' + overlay.width + 'x' + overlay.height + ' differing ' + differing + ' worst channel difference ' + worst)
      expect(worst).toBeLessThanOrEqual(2)
    } finally {
      keepMoreBelow.disconnect()
      band.remove()
      still.remove()
      timelineRoot.removeAttribute('data-timeline-more-below')
      root.classList.toggle('dark', wasDark)
      await frames(3)
    }
  })
}
