// A browser clamps scrollTop when content shrinks below the viewport, but the scroll event reporting
// that clamp waits for the next rendering update. A commit in between can grow the content again
// (readOlder prepending a page, a streamed chunk), so the event alone reads as an upward user scroll.
// Real Chromium layout reproduces that ordering here: the clamp is applied by a forced layout read,
// the growth lands before the event, and only then does the scroll event arrive.
import { createElement, type RefObject } from 'react'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import type { LegendListRef } from '@legendapp/list/react'
import { afterEach, describe, expect, it } from 'vitest'
import { attachTimelineViewport, type TimelineNavigation } from '../../../components/chat/timelineViewport'
import { useTimelineEndPin } from '../../../components/chat/useTimelineEndPin'

const VIEWPORT = 721
const frames = async (count: number) => {
  for (let index = 0; index < count; index += 1) await new Promise((resolve) => requestAnimationFrame(resolve))
}

const cleanups: Array<() => void> = []
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup()
})

async function mountScroller(height: number) {
  const scroller = document.createElement('div')
  scroller.style.cssText = `height:${VIEWPORT}px;overflow-y:auto;overflow-anchor:none`
  const content = document.createElement('div')
  content.style.height = `${height}px`
  scroller.append(content)
  document.body.append(scroller)
  cleanups.push(() => scroller.remove())
  return { scroller, content }
}

async function settleAtEnd(scroller: HTMLElement) {
  scroller.scrollTop = scroller.scrollHeight
  await frames(2)
  expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBe(0)
}

// The shrink commit: reading layout applies the clamp now; its scroll event is still pending.
async function shrinkThenGrowBeforeTheClampEvent(scroller: HTMLElement, content: HTMLElement) {
  const before = scroller.scrollTop
  content.style.height = '5564px'
  expect(scroller.scrollTop).toBe(before - 36)
  // The microtask checkpoint after that commit, ahead of the next commit.
  await Promise.resolve()
  // The next commit grows the content before the clamp's scroll event is dispatched.
  content.style.height = '67077px'
  expect(scroller.scrollHeight).toBe(67077)
  expect(scroller.scrollTop).toBe(before - 36)
}

describe('timeline scroll clamp reported after later growth', () => {
  it('does not release follow from the viewport', async () => {
    const { scroller, content } = await mountScroller(5600)
    const viewport = attachTimelineViewport(scroller)
    cleanups.push(viewport.dispose)
    const navigations: TimelineNavigation[] = []
    viewport.subscribe((navigation) => navigations.push(navigation))
    await settleAtEnd(scroller)
    navigations.length = 0

    await shrinkThenGrowBeforeTheClampEvent(scroller, content)
    await frames(3)

    expect(navigations).toEqual([])
  })

  it('still reports an upward scroll when a commit lands before its scroll event', async () => {
    const { scroller, content } = await mountScroller(5600)
    const viewport = attachTimelineViewport(scroller)
    cleanups.push(viewport.dispose)
    const navigations: TimelineNavigation[] = []
    viewport.subscribe((navigation) => navigations.push(navigation))
    await settleAtEnd(scroller)
    navigations.length = 0

    // Chained from an embedded frame, so no wheel, touch or key reaches the timeline.
    scroller.scrollTop -= 600
    content.style.height = '6000px'
    await Promise.resolve()
    content.style.height = '6400px'
    await frames(3)

    expect(navigations).toEqual([{ source: 'scroll' }])
  })

  it('keeps the end pin following the growth', async () => {
    const { scroller, content } = await mountScroller(5600)
    await settleAtEnd(scroller)
    const listRef: RefObject<LegendListRef | null> = {
      current: { getScrollableNode: () => scroller, getState: () => ({}) } as unknown as LegendListRef,
    }
    const host = document.createElement('div')
    document.body.append(host)
    const root = createRoot(host)
    cleanups.push(() => {
      root.unmount()
      host.remove()
    })
    function Pin() {
      useTimelineEndPin({ listRef, scrollNode: scroller, viewport: null, enabled: true, smooth: false })
      return null
    }
    flushSync(() => root.render(createElement(Pin)))
    await frames(2)

    await shrinkThenGrowBeforeTheClampEvent(scroller, content)
    await frames(3)
    // Later growth must still be pinned, so the pin cannot have read the clamp as a scroll-up.
    content.style.height = '68000px'
    await frames(3)

    expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(1)
  })
})
