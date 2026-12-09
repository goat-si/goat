import { HostProvider, loadHostFromLocation } from '../../../../host/HostProvider'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { AgentsSurface } from '../../../../agents/AgentsSurface'
import type { AgentEntry, AgentProjection } from '../../../../agents/model'
import type { AgentDetailData } from '../../../../agents/AgentDetail'
import type { StopResult } from '../../../../agents/stopAgents'
import { V1Boundary } from '../../V1Boundary'

const hostContext = await loadHostFromLocation()

function fixture(total: number): AgentProjection {
  const entries: AgentEntry[] = Array.from({ length: total }, (_, i) => ({ key: `agent-${String(i).padStart(3, '0')}`, origin: i % 2 ? 'provider_native' : 'app_owned', parentThreadId: 'parent', childThreadId: i % 2 ? null : `child-${i}`, itemId: i % 2 ? `item-${i}` : null, runId: `run-${i}`, driver: i % 2 ? 'engine' : null, subagentId: i % 2 ? `native-${i}` : null, title: `Agent ${String(i).padStart(3, '0')}`, task: `Inspect task ${i}`, providerInstanceId: null, model: 'Model', effort: null, lifecycle: i === 1 ? 'failed' : 'running', needsYou: i === 2, createdAt: i, updatedAt: i, summary: 'summary must not be copied', canOpen: i % 2 === 0, canStop: true, canOpenDetail: true }))
  return { entries, counts: { total, running: total - 1, needsYou: 1, failed: 1, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1 }
}
const frame = () => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))

it('keeps a single column in wide and narrow panels, steps between agents, and returns to the list', async () => {
  await page.viewport(1200, 800)
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={fixture(2)} providers={[]} visible onOpenThread={() => {}} loadDetail={async agent => ({ kind: 'available', activity: agent.title, finalResponse: null })} /></V1Boundary></HostProvider>))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    expect(host.querySelector('aside')).toBeNull()
    await userEvent.click(page.getByRole('button', { name: 'Previous agent' }))
    await expect.poll(() => host.querySelector('[aria-label="Agent detail"] h2')?.textContent).toBe('Agent 001')
    ;(host.firstElementChild as HTMLElement).style.width = '500px'
    expect(host.querySelector('aside')).toBeNull()
    await userEvent.click(page.getByRole('button', { name: 'Back' }))
    expect(host.querySelector('[aria-label="Agent detail"]')).toBeNull()
  } finally { root.unmount(); host.remove() }
})

it('virtualizes 100 rows, scrolls to the end, and preserves list state after detail', async () => {
  await page.viewport(1100, 800)
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const load = vi.fn(async (): Promise<AgentDetailData> => ({ kind: 'available', activity: 'Reading files', finalResponse: 'Completed review' }))
  const open = vi.fn()
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={fixture(100)} providers={[]} visible onOpenThread={open} loadDetail={load} /></V1Boundary></HostProvider>))
    await frame()
    expect(host.querySelectorAll('[data-agent-row]').length).toBeGreaterThan(0)
    expect(host.querySelectorAll('[data-agent-row]').length).toBeLessThan(100)
    expect(load).not.toHaveBeenCalled()
    const scroll = [...host.querySelectorAll<HTMLElement>('div')].find(node => node.scrollHeight > node.clientHeight && getComputedStyle(node).overflowY === 'auto')!
    expect(scroll).toBeDefined()
    const times: number[] = []
    for (let i = 0; i <= 15; i++) { await new Promise<void>(resolve => requestAnimationFrame(time => { times.push(time); scroll.scrollTop = (scroll.scrollHeight - scroll.clientHeight) * i / 15; resolve() })) }
    await frame()
    console.log(`100-agent scroll: ${times.length - 1} frames, max interval ${Math.max(...times.slice(1).map((t, i) => t - times[i]!)).toFixed(1)}ms`)
    await expect.element(page.getByRole('button', { name: 'Details for Agent 099' })).toBeVisible()
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 099' }))
    await expect.element(page.getByText('Reading files')).toBeVisible()
    expect(host.textContent).toContain('Completed review')
    expect(host.textContent).not.toContain('summary must not be copied')
    expect(load).toHaveBeenCalledOnce()
    expect(host.textContent).not.toContain('Open thread')
    await userEvent.click(page.getByRole('button', { name: 'Back' }))
    expect(scroll.scrollTop).toBeGreaterThan(0)
    ;(host.querySelector('[aria-label="Details for Agent 099"]') as HTMLButtonElement).focus()
    await userEvent.keyboard('{Enter}')
    await expect.element(page.getByText('Completed review')).toBeVisible()
    expect(open).not.toHaveBeenCalled()
  } finally { root.unmount(); host.remove() }
})

it('filters, selects across filters, opens child threads and displays mixed stop outcomes', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const load = vi.fn(async (): Promise<AgentDetailData> => ({ kind: 'available', activity: null, finalResponse: null }))
  const open = vi.fn()
  let finish!: (results: StopResult[]) => void
  const stop = vi.fn(() => new Promise<StopResult[]>(resolve => { finish = resolve }))
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={fixture(30)} providers={[]} visible onOpenThread={open} onOpenAgent={agent => { if (agent.childThreadId) open(agent.childThreadId) }} loadDetail={load} stopAgents={stop} /></V1Boundary></HostProvider>))
    await frame()
    expect(host.querySelector('input[aria-label="Filter agents"]')).not.toBeNull()
    expect(host.querySelector('select')).toBeNull()
    await userEvent.click(page.getByRole('button', { name: 'Stop all' }))
    expect(stop).toHaveBeenCalledOnce()
    expect(stop.mock.calls[0]![0]).toHaveLength(30)
    expect(host.textContent).toContain('Stopping 30 agents…')
    finish(fixture(30).entries.map((entry, i) => ({ key: entry.key, status: i === 1 ? 'unsupported' : i === 2 ? 'stopping' : i === 3 ? 'failed' : 'stopped' })))
    await expect.poll(() => host.textContent?.includes('unsupported')).toBe(true)
    expect(host.textContent).toContain('stopping')
    expect(host.textContent).toContain('failed')
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await userEvent.click(page.getByRole('button', { name: 'Full View' }))
    expect(open).toHaveBeenCalledWith('child-0')
    expect(host.textContent).not.toMatch(/approve|answer/i)
  } finally { root.unmount(); host.remove() }
})

it('disables stopping without a run and retries a failed detail read', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const projection = fixture(2)
  projection.entries = projection.entries.map(entry => ({ ...entry, runId: null, canStop: false }))
  const stop = vi.fn(async () => [])
  const load = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce({ kind: 'available', activity: 'Recovered', finalResponse: null })
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={projection} providers={[]} visible onOpenThread={() => {}} loadDetail={load} stopAgents={stop} /></V1Boundary></HostProvider>))
    await frame()
    expect(host.querySelector('[aria-label="Stop Agent 000"]')).toBeNull()
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await expect.element(page.getByText(/Could not load activity: offline/)).toBeVisible()
    await userEvent.click(page.getByRole('button', { name: 'Retry' }))
    await expect.element(page.getByText('Recovered')).toBeVisible()
    expect(stop).not.toHaveBeenCalled()
  } finally { root.unmount(); host.remove() }
})

it('aborts detail reads on selection change and hide; missing native item is explicit', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const projection = fixture(4)
  projection.entries = projection.entries.map((entry, i) => i === 3 ? { ...entry, itemId: null } : entry)
  const signals: AbortSignal[] = []
  const load = vi.fn((_agent: AgentEntry, signal: AbortSignal) => { signals.push(signal); return new Promise<AgentDetailData>(() => {}) })
  const render = (visible: boolean) => flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={projection} providers={[]} visible={visible} onOpenThread={() => {}} loadDetail={load} /></V1Boundary></HostProvider>))
  try {
    render(true); await frame()
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await expect.poll(() => signals.length).toBe(1)
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 001' }))
    await expect.poll(() => signals.length).toBe(2)
    expect(signals[0]!.aborted).toBe(true)
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 003' }))
    expect(signals[1]!.aborted).toBe(true)
    await expect.element(page.getByText('Native activity is unavailable for this agent')).toBeVisible()
    expect(load).toHaveBeenCalledTimes(2)
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await expect.poll(() => signals.length).toBe(3)
    render(false)
    expect(signals[2]!.aborted).toBe(true)
  } finally { root.unmount(); host.remove() }
})

it('clears old detail immediately when the selected agent or its run changes', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  let projection = fixture(2)
  const signals: AbortSignal[] = []
  const load = vi.fn((_agent: AgentEntry, signal: AbortSignal): Promise<AgentDetailData> => {
    signals.push(signal)
    return signals.length === 1
      ? Promise.resolve({ kind: 'available', activity: 'Previous activity', finalResponse: 'Previous response' })
      : new Promise(() => {})
  })
  const onOpenThread = () => {}
  const render = () => flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={projection} providers={[]} visible onOpenThread={onOpenThread} loadDetail={load} /></V1Boundary></HostProvider>))
  try {
    render(); await frame()
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await expect.element(page.getByText('Previous response')).toBeVisible()
    projection = { ...projection, entries: projection.entries.map(agent => agent.key === 'agent-000' ? { ...agent, runId: 'replacement-run' } : agent) }
    render()
    expect(host.textContent).not.toContain('Previous activity')
    expect(host.textContent).not.toContain('Previous response')
    expect(host.textContent).toContain('Loading activity')
    await expect.poll(() => signals.length).toBe(2)
    expect(signals[0]!.aborted).toBe(true)
    expect(load.mock.calls[1]![0].runId).toBe('replacement-run')
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 001' }))
    await expect.poll(() => signals.length).toBe(3)
    expect(signals[1]!.aborted).toBe(true)
    expect(host.textContent).not.toContain('Previous response')
  } finally { root.unmount(); host.remove() }
})

it('applies live detail updates only while the selected detail is visible', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const updates: Array<(data: AgentDetailData) => void> = []
  const load = vi.fn(async (_agent: AgentEntry, _signal: AbortSignal, update?: (data: AgentDetailData) => void): Promise<AgentDetailData> => {
    updates.push(update!)
    return { kind: 'available', activity: null, finalResponse: null }
  })
  const render = (visible: boolean) => flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={fixture(2)} providers={[]} visible={visible} onOpenThread={() => {}} loadDetail={load} /></V1Boundary></HostProvider>))
  try {
    render(true); await frame()
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await expect.poll(() => updates.length).toBe(1)
    flushSync(() => updates[0]!({ kind: 'available', activity: 'New activity', finalResponse: 'New answer' }))
    expect(host.textContent).toContain('New answer')
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 001' }))
    await expect.poll(() => updates.length).toBe(2)
    flushSync(() => updates[0]!({ kind: 'available', activity: null, finalResponse: 'Stale answer' }))
    expect(host.textContent).not.toContain('Stale answer')
    render(false)
    flushSync(() => updates[1]!({ kind: 'available', activity: null, finalResponse: 'Hidden answer' }))
    expect(host.textContent).not.toContain('Hidden answer')
  } finally { root.unmount(); host.remove() }
})

it('shows the full recorded task and the agent source in detail', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const full = 'Shared scope preamble. '.repeat(12) + 'Name the prime 5.'
  const load = vi.fn(async (agent: AgentEntry): Promise<AgentDetailData> => agent.origin === 'provider_native'
    ? { kind: 'available', activity: null, finalResponse: '5 is a prime number.', task: full }
    : { kind: 'available', activity: null, finalResponse: null })
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 900, height: 600 }}><AgentsSurface projection={fixture(2)} providers={[]} visible onOpenThread={() => {}} loadDetail={load} /></V1Boundary></HostProvider>))
    await frame()
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 001' }))
    await expect.element(page.getByText('Name the prime 5.', { exact: false })).toBeVisible()
    // The task title and what the agent is, on two lines (goat2_ts_agents_panel_render, GOAT 1 SubagentRow layout).
    await expect.poll(() => host.querySelector('[data-agent-detail-task]')?.textContent).toBe('Inspect task 1')
    await expect.poll(() => host.querySelector('[data-agent-detail-meta]')?.textContent).toContain("Provider subagent · Model")
    await userEvent.click(page.getByRole('button', { name: 'Back' }))
    if (host.querySelector('[aria-label="Agent detail"]')) await userEvent.click(page.getByRole('button', { name: 'Back' }))
    await userEvent.click(page.getByRole('button', { name: 'Details for Agent 000' }))
    await expect.poll(() => host.querySelector('[data-agent-detail-task]')?.textContent).toBe('Inspect task 0')
    await expect.poll(() => host.querySelector('[data-agent-detail-meta]')?.textContent).toContain("GOAT thread")
  } finally { root.unmount(); host.remove() }
})

it('keeps status visible at 320px without counters or selection controls', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const projection = fixture(5)
  projection.entries = projection.entries.map((entry, index) => ({ ...entry, lifecycle: index < 2 ? 'running' : 'interrupted', task: 'A long delegated task that must truncate before the status label' }))
  const stop = vi.fn(async () => [])
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 320, height: 600 }}><AgentsSurface projection={projection} providers={[]} visible onOpenThread={() => {}} loadDetail={async () => ({ kind: 'unavailable', reason: 'Unavailable' })} stopAgents={stop} /></V1Boundary></HostProvider>))
    await frame()
    expect(host.querySelector('input, select')).toBeNull()
    expect(host.textContent).not.toMatch(/shown of|represented|history partial|Select all/)
    expect(host.textContent).toContain('Working')
    expect(host.textContent).toContain('Stopped')
    expect(host.textContent).not.toContain('Completed')
    for (const row of host.querySelectorAll<HTMLElement>('[data-agent-row]')) {
      const status = row.querySelector<HTMLElement>('.tabular-nums')!
      expect(status.getBoundingClientRect().right).toBeLessThanOrEqual(row.getBoundingClientRect().right)
    }
    const button = host.querySelector<HTMLButtonElement>('[aria-label="Stop Agent 000"]')!
    button.focus()
    await userEvent.keyboard('{Enter}')
    await expect.poll(() => stop.mock.calls.length).toBe(1)
  } finally { root.unmount(); host.remove() }
})

it('shows the running and completed roster at full and narrow widths', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const projection = fixture(5)
  const now = Date.now()
  projection.entries = projection.entries.map((entry, index) => ({ ...entry, lifecycle: index < 2 ? 'running' : 'done', needsYou: false, task: `Review task ${index + 1}`, createdAt: now - 120000, updatedAt: now - 30000 }))
  const render = (width: number) => flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width, height: 500 }}><AgentsSurface projection={projection} providers={[]} visible onOpenThread={() => {}} loadDetail={async () => ({ kind: 'unavailable', reason: 'Unavailable' })} stopAgents={async () => []} /></V1Boundary></HostProvider>))
  try {
    await page.viewport(1200, 900)
    render(560); await frame()
    expect(host.textContent).toContain('Working')
    expect(host.textContent).toContain('Completed')
    await userEvent.hover(host.querySelector('[data-agent-group-heading]')!)
    render(320); await frame()
    await userEvent.hover(host.querySelector<HTMLElement>('[data-agent-row]')!)
    await expect.element(page.getByRole('button', { name: 'Stop Agent 000' })).toBeVisible()
  } finally { root.unmount(); host.remove() }
})
