import './app.css'
import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { HostProvider } from './host/HostProvider'
import { ThreadHeaderBreadcrumb } from './ThreadHeaderBreadcrumb'
import { HostClient } from './host/client'
import { memoryStorage } from './host/outbox'
import { demoWorld } from './host/demoWorld'
import { FakeHost } from './host/fakeHost'
import { ThreadMode } from './threads/ThreadMode'
import { DEFAULT_UI } from './ui-state/uiState'

// Owner report 2026-12-09: a long parent title (a first-message fallback) pushed the open child thread's title to the
// right edge of the header breadcrumb, leaving it a few characters wide. The parent crumb has a bounded width and the
// open thread's title keeps the room it needs.
const PARENT_TITLE = '한번 전체 리포지토리를 조망해봐 지금 prd랑 병목지점이 있는지에 대해서 우리가 part 0 부터 지금까지 나아온것 중에서 어디가 막혔는지 정리해줘 그리고 다음 단계도 알려줘 부탁'
const CHILD_TITLE = '[Part 6 $cxc-loop] Cross-lane gate fixes'

for (const [width, height] of [[1280, 800], [900, 800]] as const) it(`keeps the open child title readable beside a 100-character parent title at ${width}x${height}`, async () => {
  expect([...PARENT_TITLE].length).toBe(100)
  expect([...CHILD_TITLE].length).toBe(40)
  await page.viewport(width, height)
  const world = demoWorld()
  world.threads['t-reviewer']!.card.title = PARENT_TITLE
  world.threads['t-review-7712']!.card.title = CHILD_TITLE
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = `width:${width}px;height:${height}px`; document.body.append(host)
  const root = createRoot(host)
  function App() {
    const [ui, update] = useState<typeof DEFAULT_UI>({ ...DEFAULT_UI, mode: 'threads' as const, threadId: 't-review-7712' as string | null })
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={(patch) => update((prev) => ({ ...prev, ...(typeof patch === 'function' ? patch(prev) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    root.render(<App />)
    await vi.waitFor(() => expect(document.querySelector('[data-thread-header-title]')?.textContent).toBe(CHILD_TITLE), { timeout: 10000 })
    const nav = document.querySelector<HTMLElement>('nav[aria-label="Thread breadcrumb"]')!
    const parentButton = nav.querySelector<HTMLElement>('button')!
    expect(parentButton.textContent).toBe(PARENT_TITLE)
    const parentCrumb = parentButton.closest('li')!
    const parentText = parentButton.querySelector<HTMLElement>('[data-slot="workspace-breadcrumb-text"]')!
    const titleText = nav.querySelector<HTMLElement>('[data-thread-header-title] [data-slot="workspace-breadcrumb-text"]')!
    const navWidth = nav.getBoundingClientRect().width
    const parentWidth = parentCrumb.getBoundingClientRect().width
    const titleWidth = titleText.getBoundingClientRect().width
    // scrollWidth rounds to integer pixels. Compare the box and the uncut text in fractional CSS pixels.
    const titleRange = document.createRange()
    titleRange.selectNodeContents(titleText)
    const titleNeeds = titleRange.getBoundingClientRect().width
    const measured = { navWidth, parentWidth, titleWidth, titleNeeds }
    // The parent crumb is cut short with an ellipsis inside a bounded width ...
    expect(parentText.scrollWidth, JSON.stringify(measured)).toBeGreaterThan(parentText.clientWidth)
    expect(parentWidth, JSON.stringify(measured)).toBeLessThanOrEqual(Math.min(256, navWidth * 0.25) + 1)
    // ... and the open thread's title gets the larger share: the whole title when it fits in what the ancestors leave,
    // and never less than the parent crumb.
    expect(titleWidth, JSON.stringify(measured)).toBeGreaterThan(parentWidth)
    expect(titleWidth, JSON.stringify(measured)).toBeGreaterThanOrEqual(Math.min(titleNeeds, navWidth * 0.45))
  } finally { root.unmount(); client.close(); host.remove() }
})

// A narrow window (UX audit R12): with 66 to 121 px the project was cut to a letter or less, a stray "/" stood before
// the title, and the title itself had 40 px.
it('gives a narrow header to the title alone, and shows the project again once both fit', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  try {
    root.render(<ThreadHeaderBreadcrumb project="api-server" title="Refactor billing webhooks" />)
    await vi.waitFor(() => expect(host.querySelector('[data-thread-header-title]')).not.toBeNull())
    const measure = (width: number) => {
      host.style.cssText = `display:flex;width:${width}px`
      const nav = host.querySelector<HTMLElement>('nav')!
      const crumbs = [...nav.querySelectorAll<HTMLElement>('li')]
      return {
        shown: crumbs.filter((crumb) => crumb.getBoundingClientRect().width > 0).map((crumb) => crumb.textContent),
        title: Math.round(crumbs.at(-1)!.getBoundingClientRect().width),
        opacity: getComputedStyle(nav).opacity,
      }
    }
    for (const width of [66, 81, 121]) expect(measure(width)).toEqual({ shown: ['Refactor billing webhooks'], title: width, opacity: '1' })
    expect(measure(171).shown).toEqual(['api-server', '/', 'Refactor billing webhooks'])
    // With no room for the title either, the whole breadcrumb is transparent.
    expect(measure(51).opacity).toBe('0')
  } finally { root.unmount(); host.remove() }
})
