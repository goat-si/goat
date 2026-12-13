import { readRenderCounts, resetRenderCounts } from '../test/reactRenderCounter'
import { act, createElement } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { TimelineMinimap } from '../components/chat/TimelineMinimap.tsx'
import type { TimelineMinimapItem } from '../components/chat/timelineMinimapItems.ts'

const makeItems = (prefix: string, n: number): TimelineMinimapItem[] => Array.from({ length: n }, (_, i) => ({ id: `${prefix}-${i}`, rowIndex: i, userText: `${prefix} ${i}`, assistantText: null }))
function store(data: unknown, index: number | null, atEnd: boolean) {
  let snapshot = { data, index, atEnd }
  const listeners = new Set<() => void>()
  return {
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener) } },
    publish(nextData: unknown, nextIndex: number | null, nextEnd: boolean) {
      snapshot = { data: nextData, index: nextIndex, atEnd: nextEnd }
      for (const listener of listeners) listener()
    },
  }
}
let host: HTMLDivElement | undefined
let root: ReturnType<typeof createRoot> | undefined
afterEach(() => { if (root) act(() => root!.unmount()); host?.remove(); root = undefined; host = undefined })

it('keeps middle-to-middle positions out of render, but selects the current target', async () => {
  const items = makeItems('old', 5)
  const data = {}
  const source = store(data, 1, false)
  const select = vi.fn()
  host = document.createElement('div'); host.style.cssText = 'height:400px;width:200px'; document.body.append(host)
  root = createRoot(host)
  const base = { hasPersistentGutter: true, hitStripWidth: 40, items, currentIndex: null, atEnd: false, positionSource: source, positionData: data, stripMap: new Map(), onWheel: () => {}, onSelect: select }
  await act(async () => root!.render(createElement(TimelineMinimap, base)))
  const button = (label: string) => host!.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!
  const prev = button('Previous turn'); const next = button('Next turn')
  expect(prev.disabled).toBe(false); expect(next.disabled).toBe(false)
  resetRenderCounts()
  await act(async () => source.publish(data, 2, false))
  expect(readRenderCounts().byName.get('TimelineMinimap') ?? 0).toBe(0)
  await act(async () => next.click())
  expect(select).toHaveBeenLastCalledWith(items[3])
  await act(async () => prev.click())
  expect(select).toHaveBeenLastCalledWith(items[1])
  await act(async () => source.publish(data, 0, false))
  expect(prev.disabled).toBe(true); expect(next.disabled).toBe(false)
  await act(async () => source.publish(data, 4, true))
  expect(prev.disabled).toBe(false); expect(next.disabled).toBe(true)
  const replacement = makeItems('new', 3); const newData = {}
  await act(async () => root!.render(createElement(TimelineMinimap, { ...base, items: replacement, positionData: newData })))
  expect(prev.disabled).toBe(true); expect(next.disabled).toBe(true)
  await act(async () => source.publish(newData, 1, false))
  expect(prev.disabled).toBe(false); expect(next.disabled).toBe(false)
  await act(async () => next.click())
  expect(select).toHaveBeenLastCalledWith(replacement[2])
  const rail = host.querySelector<HTMLButtonElement>('[aria-label^="Jump to message:"]')!
  await act(async () => rail.focus())
  expect(rail.getAttribute('aria-label')).toContain('new 1')
  await act(async () => rail.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true })))
  await act(async () => rail.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })))
  expect(select).toHaveBeenLastCalledWith(replacement[0])
})

it('keeps navigation buttons quiet on text updates and calls the latest selection handler', async () => {
  host = document.createElement('div')
  document.body.append(host)
  root = createRoot(host)
  const items = makeItems('turn', 5)
  resetRenderCounts()
  const original = vi.fn()
  const next = vi.fn()
  const props = { hasPersistentGutter: true, hitStripWidth: 40, items, currentIndex: 1, atEnd: false, stripMap: new Map(), onWheel: () => {}, onSelect: original }
  await act(async () => root!.render(createElement(TimelineMinimap, props)))
  expect(readRenderCounts().byName.get('TimelineMinimapNavigationButton')).toBeGreaterThan(0)
  resetRenderCounts()
  const updated = items.map((item) => ({ ...item, assistantText: 'new text' }))
  await act(async () => root!.render(createElement(TimelineMinimap, { ...props, items: updated, currentIndex: 2, onSelect: next })))
  const renders = readRenderCounts().byName.get('TimelineMinimapNavigationButton') ?? 0
  await act(async () => host!.querySelector<HTMLButtonElement>('[aria-label="Next turn"]')!.click())
  expect(next).toHaveBeenCalledWith(updated[3])
  await act(async () => host!.querySelector<HTMLButtonElement>('[aria-label="Previous turn"]')!.click())
  expect(next).toHaveBeenLastCalledWith(updated[1])
  expect(original).not.toHaveBeenCalled()
  expect(renders).toBe(0)
  resetRenderCounts()
  await act(async () => root!.render(createElement(TimelineMinimap, { ...props, items: updated, currentIndex: 0, onSelect: next })))
  expect(host.querySelector<HTMLButtonElement>('[aria-label="Previous turn"]')!.disabled).toBe(true)
  expect(host.querySelector<HTMLButtonElement>('[aria-label="Next turn"]')!.disabled).toBe(false)
  expect(readRenderCounts().byName.get('TimelineMinimapNavigationButton')).toBe(1)
})
