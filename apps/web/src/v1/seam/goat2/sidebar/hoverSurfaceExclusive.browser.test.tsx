// GOAT 2: a sidebar thread row with a live browser space shows exactly one floating hover surface at a time (its
// space preview card, the row's details tooltip, or a row control's tooltip), and a long Korean/English page title
// and URL stay inside the preview card.
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { scopeThreadRef } from '@goat2/client/scoped-refs'
import { EnvironmentId, ThreadId } from '@goat2/contracts'
import { V1I18n } from '@v1/surfaces'
import { App } from '../../../../App'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost } from '../../../../host/fakeHost'
import { withOwnerLoad } from '../../../../host/demoOwnerLoad'
import { UiStore } from '../../../../ui-state/uiState'
import { applyPreviewDesktopState, openGoat2BrowserTab, removeGoat2BrowserTabs } from '../../previewStateStore'

const LONG_TITLE = 'Part 20 · 사내 맥북 풀 임대 · Ephemeral VM 사업 · Cloud-First 온보딩 | GOAT 2 PRD · 장기 임대 계약 조건과 반납 절차 정리'
const LONG_URL = 'https://goat2-very-long-preview-subdomain-for-overflow-checks.lidgeai.example.com/prd/part-20'

const previewCards = () => [...document.querySelectorAll<HTMLElement>('[data-thread-hover-preview-card]')]
const openTooltips = () => [...document.querySelectorAll<HTMLElement>('[data-slot="tooltip-popup"][data-open]')]
const visibleSurfaces = () => previewCards().length + openTooltips().length

/** Samples the visible floating surfaces on every frame while `run` moves the pointer, and returns the most seen at once. */
async function maxSurfacesDuring(run: () => Promise<void>, settleMs = 450): Promise<number> {
  let max = visibleSurfaces()
  let sampling = true
  const sample = () => {
    max = Math.max(max, visibleSurfaces())
    if (sampling) requestAnimationFrame(sample)
  }
  requestAnimationFrame(sample)
  await run()
  // discipline-allow: test-fixed-sleep -- an observation window: every frame of it is sampled for overlapping surfaces; no result is read after it
  await new Promise((resolve) => setTimeout(resolve, settleMs))
  sampling = false
  return Math.max(max, visibleSurfaces())
}

/** The fewest preview cards seen on any frame over `ms`: proves an open card stays open. */
async function minCardsOver(ms: number): Promise<number> {
  let min = previewCards().length
  let sampling = true
  const sample = () => {
    min = Math.min(min, previewCards().length)
    if (sampling) requestAnimationFrame(sample)
  }
  requestAnimationFrame(sample)
  // discipline-allow: test-fixed-sleep -- an observation window: every frame of it is sampled for the open card; no result is read after it
  await new Promise((resolve) => setTimeout(resolve, ms))
  sampling = false
  return Math.min(min, previewCards().length)
}

it('shows one sidebar hover surface at a time and keeps long preview titles inside the card', async () => {
  await page.viewport(1440, 900)
  const away = document.createElement('div'); away.style.cssText = 'position:fixed;right:0;bottom:0;width:20px;height:20px;z-index:999999'; away.dataset.testid = 'pointer-away'; document.body.append(away)
  await userEvent.hover(page.getByTestId('pointer-away'))
  const fake = new FakeHost(withOwnerLoad(demoWorld()))
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: null, sidebarOpen: true }, null)
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root = createRoot(host)
  let spaceKey: string | null = null
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
    await vi.waitFor(() => expect(document.querySelectorAll('[data-testid="sidebar-row-card"]').length).toBeGreaterThan(5), { timeout: 20000 })
    const rows = [...document.querySelectorAll<HTMLElement>('[data-testid="sidebar-row-card"]')]
      .filter((el) => { const r = el.getBoundingClientRect(); return r.top > 60 && r.bottom < 820 })
    const withAction = rows.filter((el) => el.querySelector('button[aria-label="Mark done"], button[aria-label="Reopen"]'))
    const row = withAction[0]!
    const other = withAction.find((el) => el !== row && !el.contains(row) && !row.contains(el))!
    expect(row).toBeDefined()
    expect(other).toBeDefined()

    // Give the row a live browser space whose page title and URL are far wider than the card.
    spaceKey = row.getAttribute('data-sidebar-row')!
    const split = spaceKey.lastIndexOf(':')
    const ref = scopeThreadRef(EnvironmentId.make(spaceKey.slice(0, split)), ThreadId.make(spaceKey.slice(split + 1)))
    openGoat2BrowserTab(ref, 'tab-long', LONG_URL)
    applyPreviewDesktopState(ref, 'tab-long', {
      hasWebContents: true,
      navStatus: { _tag: 'Success', url: LONG_URL, title: LONG_TITLE },
      canGoBack: false, canGoForward: false, loading: false, zoomFactor: 1, pictureInPicture: false,
      colorScheme: 'system', audioMuted: false, audible: false, controller: 'agent', favicon: null,
    })
    await vi.waitFor(() => expect(row.hasAttribute('data-sidebar-hover-preview-trigger')).toBe(true))

    const title = row.querySelector<HTMLElement>('span.truncate')!
    const action = row.querySelector<HTMLButtonElement>('button[aria-label="Mark done"], button[aria-label="Reopen"]')!
    const actionLabel = action.getAttribute('aria-label')!

    // 1. Row body: the space preview card is the only surface; the row's details tooltip stays closed.
    const onRow = await maxSurfacesDuring(() => userEvent.hover(title))
    await vi.waitFor(() => expect(previewCards()).toHaveLength(1))
    expect(openTooltips()).toHaveLength(0)
    expect(onRow).toBe(1)

    // 2. The card holds the long title and URL inside its own box: nothing inside it is laid out past its edges.
    const card = previewCards()[0]!
    expect(card.textContent).toContain('사내 맥북 풀 임대')
    const box = card.getBoundingClientRect()
    expect(card.scrollWidth).toBeLessThanOrEqual(card.clientWidth)
    const bleeding = [...card.querySelectorAll<HTMLElement>('*')].filter((el) => {
      const r = el.getBoundingClientRect()
      return r.width > 0 && (r.left < box.left - 0.5 || r.right > box.right + 0.5)
    })
    expect(bleeding.map((el) => el.tagName + '.' + el.className)).toEqual([])
    for (const text of [...card.querySelectorAll<HTMLElement>('.truncate')]) {
      expect(text.getBoundingClientRect().right).toBeLessThanOrEqual(box.right + 0.5)
    }

    // 3. Row control: its tooltip replaces the card, never joins it; back on the row body the card returns alone.
    const onAction = await maxSurfacesDuring(() => userEvent.hover(action))
    await vi.waitFor(() => expect(openTooltips().map((el) => el.textContent?.trim())).toEqual([actionLabel]))
    expect(previewCards()).toHaveLength(0)
    expect(onAction).toBe(1)
    const backOnRow = await maxSurfacesDuring(() => userEvent.hover(title))
    await vi.waitFor(() => expect(previewCards()).toHaveLength(1))
    expect(openTooltips()).toHaveLength(0)
    expect(backOnRow).toBe(1)

    // 3b. On the way to the card the pointer crosses the sidebar's resize edge, a hint tooltip trigger: the card stays.
    const edge = document.querySelector<HTMLElement>('[data-sidebar-resize-handle]')!
    expect(edge).not.toBeNull()
    edge.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }))
    expect(await minCardsOver(100)).toBe(1)

    // 3c. Leaving the row and coming back within the close delay cancels the close.
    row.dispatchEvent(new PointerEvent('pointerleave'))
    title.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }))
    expect(await minCardsOver(400)).toBe(1)

    // 3d. A scroll elsewhere (the timeline while an agent streams) keeps the card; scrolling the row away closes it.
    const elsewhere = document.querySelector<HTMLElement>('[data-main-well]')!
    expect(elsewhere.contains(row)).toBe(false)
    elsewhere.dispatchEvent(new Event('scroll'))
    expect(await minCardsOver(100)).toBe(1)
    let scroller: HTMLElement | null = row.parentElement
    while (scroller && !/(auto|scroll)/.test(getComputedStyle(scroller).overflowY)) scroller = scroller.parentElement
    expect(scroller).not.toBeNull()
    scroller!.dispatchEvent(new Event('scroll'))
    await vi.waitFor(() => expect(previewCards()).toHaveLength(0))
    await userEvent.hover(action)
    await userEvent.hover(title)
    await vi.waitFor(() => expect(previewCards()).toHaveLength(1))

    // 4. Another row: the card closes as its details tooltip opens, with at most one surface on screen throughout.
    const otherTitle = other.querySelector<HTMLElement>('span.truncate')!
    const onOther = await maxSurfacesDuring(() => userEvent.hover(otherTitle), 600)
    await vi.waitFor(() => expect(openTooltips()).toHaveLength(1))
    expect(previewCards()).toHaveLength(0)
    expect(onOther).toBe(1)

    // 5. Keyboard focus on another row's control while the card is open by hover: the card gives way to its tooltip.
    await userEvent.hover(title)
    await vi.waitFor(() => expect(previewCards()).toHaveLength(1))
    const otherAction = other.querySelector<HTMLButtonElement>('button[aria-label="Mark done"], button[aria-label="Reopen"]')!
    await userEvent.keyboard('{Tab}')
    otherAction.focus()
    await vi.waitFor(() => expect(previewCards()).toHaveLength(0))
    // The Tab press first focuses the top bar, whose hint closes as focus moves on.
    await vi.waitFor(() => expect(openTooltips().filter((el) => el.textContent?.trim() !== actionLabel)).toEqual([]))
    expect(previewCards()).toHaveLength(0)
    otherAction.blur()

    // 6. Leaving the sidebar leaves nothing behind.
    await userEvent.hover(away)
    await vi.waitFor(() => expect(visibleSurfaces()).toBe(0))
  } finally {
    if (spaceKey !== null) removeGoat2BrowserTabs(spaceKey, ['tab-long'])
    root.unmount(); client.close(); host.remove(); away.remove()
  }
}, 30000)
