import { Profiler } from 'react'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { expect, it } from 'vitest'
import { AgentTimelineSection } from '../../../../agents/AgentTimelineSection'
import type { AgentEntry, AgentProjection } from '../../../../agents/model'
import { V1Boundary } from '../../V1Boundary'

function projection(total: number): AgentProjection {
  const entries: AgentEntry[] = Array.from({ length: total }, (_, i) => ({
    key: `agent-${i}`, origin: 'app_owned', parentThreadId: 'p', childThreadId: null,
    driver: null, subagentId: null, title: `Agent ${i}`, task: null, providerInstanceId: null,
    model: 'GPT-6', effort: 'High', lifecycle: 'running', needsYou: true, createdAt: 1,
    updatedAt: 1, summary: null, canOpen: true, canStop: true, canOpenDetail: true,
  }))
  return { entries, counts: { total, running: total, needsYou: total, failed: 0, done: 0 },
    loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1 }
}

it('measures rendered updates for 30 running agents', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const samples: number[] = []
  const base = projection(30)
  try {
    for (let i = 0; i < 65; i++) {
      const next = { ...base, sourceRevision: i, entries: base.entries.map(a => ({ ...a, updatedAt: i + 1, needsYou: i % 2 === 0 })) }
      flushSync(() => root.render(<V1Boundary><Profiler id="agents" onRender={(_id, phase, duration) => {
        if (phase === 'update' && i >= 5) samples.push(duration)
      }}><AgentTimelineSection projection={next} expanded /></Profiler></V1Boundary>))
    }
    const sorted = samples.toSorted((a, b) => a - b)
    const median = sorted[Math.floor(sorted.length / 2)]!
    const p95 = sorted[Math.ceil(sorted.length * 0.95) - 1]!
    console.log(`30 agent React commits n=${sorted.length} median=${median.toFixed(2)}ms p95=${p95.toFixed(2)}ms`)
    expect(sorted).toHaveLength(60)
    expect(p95).toBeLessThan(16)
  } finally { root.unmount(); host.remove() }
})

it('scrolls 100 virtualized attention rows near 60fps', async () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<V1Boundary style={{ width: 700 }}><AgentTimelineSection projection={projection(100)} expanded /></V1Boundary>))
    await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
    const scroll = [...host.querySelectorAll<HTMLElement>('div')].find(node => node.scrollHeight > node.clientHeight && getComputedStyle(node).overflowY === 'auto')!
    expect(scroll).toBeDefined()
    const times: number[] = []
    let maxRows = 0
    await new Promise<void>(resolve => {
      const step = (time: number) => {
        times.push(time)
        scroll.scrollTop = (scroll.scrollHeight - scroll.clientHeight) * Math.min(1, (times.length - 1) / 120)
        maxRows = Math.max(maxRows, host.querySelectorAll('[data-agent-row]').length)
        if (times.length < 121) requestAnimationFrame(step); else resolve()
      }
      requestAnimationFrame(step)
    })
    const intervals = times.slice(1).map((time, i) => time - times[i]!)
    const fps = 1000 * intervals.length / (times.at(-1)! - times[0]!)
    const longFrames = intervals.filter(ms => ms > 25).length
    console.log(`100 agent scroll frames=${intervals.length} fps=${fps.toFixed(2)} long(>25ms)=${longFrames} maxRows=${maxRows}`)
    expect(maxRows).toBeGreaterThan(0)
    expect(maxRows).toBeLessThan(100)
    expect(fps).toBeGreaterThanOrEqual(55)
    expect(longFrames / intervals.length).toBeLessThanOrEqual(0.1)
  } finally { root.unmount(); host.remove() }
})
