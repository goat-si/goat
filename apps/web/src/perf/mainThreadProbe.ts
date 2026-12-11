/// <reference types="@vitest/browser-playwright" />
// Shared probes for the PERF-P1-04 main-thread measurements (docs/lanes/goat2_perf_workers.md).
import { cdp } from 'vitest/browser'

export const frames = (n: number) => new Promise<void>((resolve) => { const step = (k: number) => k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1)); step(n) })

/** Records long tasks (> 50 ms) from now until stop(). */
export function longTaskRecorder() {
  const durations: number[] = []
  const observer = new PerformanceObserver((list) => { for (const entry of list.getEntries()) durations.push(entry.duration) })
  observer.observe({ type: 'longtask', buffered: false })
  return {
    stop() {
      for (const entry of observer.takeRecords()) durations.push(entry.duration)
      observer.disconnect()
      const sorted = [...durations].sort((a, b) => a - b)
      const total = durations.reduce((a, b) => a + b, 0)
      return {
        durations,
        summary: {
          count: durations.length,
          over100: durations.filter((d) => d > 100).length,
          totalMs: Math.round(total),
          maxMs: Math.round(sorted.at(-1) ?? 0),
          p50Ms: Math.round(sorted[Math.floor(sorted.length / 2)] ?? 0),
        },
      }
    },
  }
}

type ProfileNode = { id: number; callFrame: { functionName: string; url: string }; children?: number[] }
type Profile = { nodes: ProfileNode[]; samples: number[]; timeDeltas: number[] }

/** Which part of the app a profile frame's script belongs to. */
export function moduleGroup(url: string): string {
  const u = url.split('?')[0] ?? ''
  if (u === '') return '(native/gc/idle)'
  if (/micromark|mdast|remark|unified|vfile|hast-util|rehype|markdown|katex|property-information|space-separated|comma-separated|decode-named|character-entities|html-url-attributes|unist/i.test(u)) return 'markdown'
  if (/@pierre\/diffs|diffRendering|parsePatch|\/diffs\//i.test(u)) return 'diffs'
  if (/highlight|shiki|oniguruma|syntax/i.test(u)) return 'highlight'
  if (/react-dom|scheduler|react\/|react-compiler/i.test(u)) return 'react'
  if (/node_modules/.test(u)) return 'other deps'
  return 'app'
}

/** A CPU profile from now until stop(): self milliseconds by module group and the top functions. */
export async function startProfile(intervalUs = 500, callersOf?: RegExp) {
  const session = cdp()
  await session.send('Profiler.enable')
  await session.send('Profiler.setSamplingInterval', { interval: intervalUs })
  await session.send('Profiler.start')
  return {
    async stop() {
      const { profile } = (await session.send('Profiler.stop')) as { profile: Profile }
      await session.send('Profiler.disable')
      const byId = new Map(profile.nodes.map((n) => [n.id, n]))
      const self = new Map<number, number>()
      profile.samples.forEach((id, i) => self.set(id, (self.get(id) ?? 0) + (profile.timeDeltas[i] ?? 0) / 1000))
      const groups: Record<string, number> = {}
      const fns = new Map<string, number>()
      for (const [id, ms] of self) {
        const node = byId.get(id)
        if (!node) continue
        const { functionName, url } = node.callFrame
        if (functionName === '(idle)' || functionName === '(program)') continue
        const group = functionName === '(garbage collector)' ? 'gc' : moduleGroup(url)
        groups[group] = (groups[group] ?? 0) + ms
        const key = (functionName || '(anonymous)') + ' ' + (url.split('?')[0]?.split('/').slice(-2).join('/') ?? '')
        fns.set(key, (fns.get(key) ?? 0) + ms)
      }
      const round = (o: Record<string, number>) => Object.fromEntries(Object.entries(o).sort((a, b) => b[1] - a[1]).map(([k, v]) => [k, Math.round(v)]))
      const top = [...fns].sort((a, b) => b[1] - a[1]).slice(0, 12).map(([k, v]) => k + ' ' + Math.round(v))
      // For self time in frames whose URL matches callersOf: the nearest app frame above them (who called the dependency).
      const callers = new Map<string, number>()
      if (callersOf) {
        const parent = new Map<number, number>()
        for (const n of profile.nodes) for (const c of n.children ?? []) parent.set(c, n.id)
        for (const [id, ms] of self) {
          const node = byId.get(id)
          if (!node || !callersOf.test(node.callFrame.url)) continue
          let up = parent.get(id)
          while (up !== undefined) {
            const f = byId.get(up)?.callFrame
            if (f?.url && moduleGroup(f.url) === 'app') break
            up = parent.get(up)
          }
          const f = up === undefined ? null : byId.get(up)?.callFrame ?? null
          const key = f ? (f.functionName || '(anonymous)') + ' ' + (f.url.split('?')[0]?.split('/').slice(-2).join('/') ?? '') : '(none)'
          callers.set(key, (callers.get(key) ?? 0) + ms)
        }
      }
      const matchedMs = Math.round([...callers.values()].reduce((a, b) => a + b, 0))
      return { groups: round(groups), top, ...(callersOf ? { matchedMs, callers: [...callers].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([k, v]) => k + ' ' + Math.round(v)) } : {}) }
    },
  }
}

type TraceEvent = { name: string; ph: string; pid: number; tid: number; dur?: number; args?: { name?: string; elementCount?: number; beginData?: { dirtyObjects?: number; totalObjects?: number; partialLayout?: boolean; stackTrace?: Array<{ functionName: string; url: string }> }; data?: { stackTrace?: Array<{ functionName: string; url: string }> } } }

/**
 * A Chromium trace from now until stop(): on the renderer main thread, style recalculations (elements restyled) and
 * layouts (objects laid out, dirty objects), each with total and largest durations, and what forced the layouts.
 */
export async function startTrace() {
  const session = cdp()
  const events: TraceEvent[] = []
  const onData = (e: { value?: readonly unknown[] }) => { if (e.value) events.push(...(e.value as TraceEvent[])) }
  session.on('Tracing.dataCollected', onData)
  await session.send('Tracing.start', {
    categories: 'devtools.timeline,disabled-by-default-devtools.timeline,disabled-by-default-devtools.timeline.stack',
    transferMode: 'ReportEvents',
  })
  return {
    async stop() {
      const complete = new Promise<void>((resolve) => { const done = () => { session.off('Tracing.tracingComplete', done); resolve() }; session.on('Tracing.tracingComplete', done) })
      await session.send('Tracing.end')
      await complete
      session.off('Tracing.dataCollected', onData)
      // Several renderers can name a thread CrRendererMain (the runner page, the test iframe, a spare renderer), and
      // the first one in the trace is not always the one that ran the test: measure the busiest one.
      const mains = events.filter((e) => e.ph === 'M' && e.name === 'thread_name' && e.args?.name === 'CrRendererMain')
      let onMain: TraceEvent[] = []
      for (const main of mains) {
        const list = events.filter((e) => e.pid === main.pid && e.tid === main.tid && e.ph === 'X')
        if (list.length > onMain.length) onMain = list
      }
      const stat = (name: string) => {
        const list = onMain.filter((e) => e.name === name)
        const ms = list.map((e) => (e.dur ?? 0) / 1000)
        return { count: list.length, totalMs: Math.round(ms.reduce((a, b) => a + b, 0)), maxMs: Math.round(Math.max(0, ...ms)) }
      }
      const layouts = onMain.filter((e) => e.name === 'Layout')
      const styles = onMain.filter((e) => e.name === 'UpdateLayoutTree')
      const median = (xs: number[]) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)] ?? 0
      const forcedBy = new Map<string, number>()
      for (const e of layouts) {
        const frame = e.args?.beginData?.stackTrace?.[0]
        const key = frame ? frame.functionName + ' ' + (frame.url.split('?')[0]?.split('/').slice(-1)[0] ?? '') : '(frame)'
        forcedBy.set(key, (forcedBy.get(key) ?? 0) + (e.dur ?? 0) / 1000)
      }
      return {
        // What the trace holds at all: an empty probe (no main-thread events) measures nothing and must not pass as a 0.
        traceEvents: events.length,
        rendererMains: mains.length,
        mainEvents: onMain.length,
        tasksOver50: onMain.filter((e) => e.name === 'RunTask' && (e.dur ?? 0) > 50_000).length,
        busyMs: Math.round(onMain.filter((e) => e.name === 'RunTask').reduce((n, e) => n + (e.dur ?? 0) / 1000, 0)),
        // Every main-thread event by name (nested events count again inside their parents).
        byNameMs: Object.fromEntries(Object.entries(onMain.reduce<Record<string, number>>((acc, e) => { acc[e.name] = (acc[e.name] ?? 0) + (e.dur ?? 0) / 1000; return acc }, {}))
          .sort((a, b) => b[1] - a[1]).slice(0, 14).map(([k, v]) => [k, Math.round(v)])),
        style: { ...stat('UpdateLayoutTree'), medianElements: median(styles.map((e) => e.args?.elementCount ?? 0)) },
        layout: {
          ...stat('Layout'),
          medianTotalObjects: median(layouts.map((e) => e.args?.beginData?.totalObjects ?? 0)),
          medianDirtyObjects: median(layouts.map((e) => e.args?.beginData?.dirtyObjects ?? 0)),
          forcedByMs: Object.fromEntries([...forcedBy].sort((a, b) => b[1] - a[1]).slice(0, 6).map(([k, v]) => [k, Math.round(v)])),
          // Every layout forced from LegendList code (any frame of the forcing stack), not only the top entries above.
          forcedByLegendListMs: Math.round(layouts
            .filter((e) => (e.args?.beginData?.stackTrace ?? []).some((f) => /legendapp/i.test(f.url) || f.functionName === 'measureContainersInLayoutEffect'))
            .reduce((n, e) => n + (e.dur ?? 0) / 1000, 0)),
        },
        paint: stat('Paint'),
        functionCall: stat('FunctionCall'),
      }
    },
  }
}

export async function collectGarbage() {
  await cdp().send('HeapProfiler.collectGarbage')
}

/** Used JS heap in MB (main thread isolate). */
export async function heapUsed(): Promise<number> {
  const { usedSize } = (await cdp().send('Runtime.getHeapUsage')) as { usedSize: number }
  return Math.round(usedSize / 1e5) / 10
}

const PROSE = [
  'The failing check comes from the cache key: the loader hashes the path before it normalises the separators, so the same file gets two keys on Windows and the second read misses.',
  'I traced the call from the route handler through the session store; the only writer that skips the lock is the background refresh, which explains why the race shows up under load and not in the unit tests.',
  'Next I will move the normalisation into the key builder, add a regression test that reads the same file through both spellings, and rerun the integration suite.',
]

/** One assistant answer of about 7 KB: headings, prose, a list, a TypeScript block and a table, varied per index. */
const prose = (n: number) => PROSE[n % PROSE.length] ?? ''

export function answerMarkdown(index: number): string {
  const code: string[] = []
  for (let i = 0; i < 40; i++) code.push('  const value' + i + ' = await loadEntry(cache, "key-' + index + '-' + i + '", { retries: ' + (i % 4) + ', timeoutMs: ' + (i * 25) + ' })')
  const rows: string[] = []
  for (let i = 0; i < 8; i++) rows.push('| src/module' + i + '.ts | ' + (i * 3 + index) + ' | ' + (i % 2 ? 'changed' : 'added') + ' | ' + (i * 7) + ' ms |')
  return [
    '## Finding ' + (index + 1),
    '',
    prose(index), '',
    prose(index + 1), '',
    '- The **loader** reads `config.cache.root` once at start-up.',
    '- The refresh task runs every *30 seconds* and takes the [session lock](https://example.com/locks).',
    '- A miss falls back to disk and costs about 4 ms.',
    '',
    '```ts',
    'export async function warm(cache: Cache): Promise<void> {',
    ...code,
    '}',
    '```',
    '',
    '| File | Hits | State | Time |',
    '| --- | --- | --- | --- |',
    ...rows,
    '',
    prose(index + 2),
    '',
  ].join('\n')
}

