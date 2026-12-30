/// <reference types="@vitest/browser-playwright" />
// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): shared probes for the owner-load measurements. Render counts
// come from the DevTools-style commit hook (reactRenderCounter, loaded before react-dom by the test file); main-thread
// CPU from Chromium's Performance domain (TaskDuration: every task the renderer ran, script, style, layout, GC).
import { cdp } from 'vitest/browser'
import { readRenderCounts, resetRenderCounts, topRenders, type RenderCounts } from './reactRenderCounter'
import { frames } from './mainThreadProbe'

let enabled = false
/** Renderer main-thread counters: task, script, style and layout milliseconds, heap MB, DOM nodes, listeners. */
export async function rendererMetrics() {
  const session = cdp()
  if (!enabled) { await session.send('Performance.enable', { timeDomain: 'threadTicks' }); enabled = true }
  const { metrics } = (await session.send('Performance.getMetrics')) as { metrics: Array<{ name: string; value: number }> }
  const m = Object.fromEntries(metrics.map((x) => [x.name, x.value]))
  return {
    taskMs: (m.TaskDuration ?? 0) * 1000,
    scriptMs: (m.ScriptDuration ?? 0) * 1000,
    styleMs: (m.RecalcStyleDuration ?? 0) * 1000,
    layoutMs: (m.LayoutDuration ?? 0) * 1000,
    heapMb: (m.JSHeapUsedSize ?? 0) / 1e6,
    nodes: m.Nodes ?? 0,
    listeners: m.JSEventListeners ?? 0,
  }
}
export type Metrics = Awaited<ReturnType<typeof rendererMetrics>>
export const delta = (a: Metrics, b: Metrics) => ({
  taskMs: Math.round(b.taskMs - a.taskMs), scriptMs: Math.round(b.scriptMs - a.scriptMs),
  styleMs: Math.round(b.styleMs - a.styleMs), layoutMs: Math.round(b.layoutMs - a.layoutMs),
})

/** Waits until React has made no commit for ms. */
export async function quiet(ms = 400, limit = 20000) {
  const start = performance.now()
  let last = readRenderCounts().commits
  let since = performance.now()
  while (performance.now() - start < limit) {
    await new Promise((r) => setTimeout(r, 50)) // discipline-allow: test-fixed-sleep live browser perf probe polls React commit quiet window
    const now = readRenderCounts().commits
    if (now !== last) { last = now; since = performance.now() } else if (performance.now() - since >= ms) return
  }
  throw new Error('React did not go quiet')
}

export interface Cost { readonly label: string; readonly commits: number; readonly renders: number; readonly taskMs: number; readonly scriptMs: number; readonly counts: RenderCounts }

/** One change and everything React and the renderer did for it, until quiet. The quiet wait itself costs ~0 ms. */
export async function measure(label: string, change: () => void | Promise<void>, quietMs = 400): Promise<Cost> {
  await quiet(quietMs)
  resetRenderCounts()
  const before = await rendererMetrics()
  await change()
  await frames(4)
  await quiet(quietMs)
  const after = await rendererMetrics()
  const counts = readRenderCounts()
  const d = delta(before, after)
  const cost = { label, commits: counts.commits, renders: counts.total, taskMs: d.taskMs, scriptMs: d.scriptMs, counts }
  console.log('Q5 ' + label + ': ' + JSON.stringify({ commits: cost.commits, renders: cost.renders, ...d }) + ' | ' + topRenders(counts, 14) + (counts.causes.length > 0 ? '\n  causes: ' + counts.causes.join(' ; ') : ''))
  return cost
}

/** Waits for a condition checked once per animation frame; returns the milliseconds it took. */
export async function until(condition: () => boolean, limit = 30000): Promise<number> {
  const start = performance.now()
  while (!condition()) {
    if (performance.now() - start > limit) throw new Error('condition not met in ' + limit + ' ms')
    await frames(1)
  }
  return performance.now() - start
}

