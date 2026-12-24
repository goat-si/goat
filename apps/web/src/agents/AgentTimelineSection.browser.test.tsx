import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { userEvent } from 'vitest/browser'
import type { BotProfile } from '@goat2/contracts-rs'
import { AgentTimelineSection } from './AgentTimelineSection'
import { AgentRunningChip } from './AgentRunningChip'
import type { AgentEntry, AgentProjection } from './model'
import { V1Boundary } from '../V1Boundary'
import { V1AgentInlineRow } from './V1AgentInlineRow'
import { ProviderSubagentBar } from '../components/chat/ProviderSubagentBar'

/** app.css is not loaded here: give the two signals their own colours and name the one an element is painted with. */
function signalOf(node: HTMLElement) {
  node.style.setProperty('--signal-needs', 'rgb(1, 2, 3)')
  node.style.setProperty('--signal-unread', 'rgb(4, 5, 6)')
  const painted = getComputedStyle(node).backgroundColor
  return painted === 'rgb(1, 2, 3)' ? 'needs-you' : painted === 'rgb(4, 5, 6)' ? 'unread' : painted
}

function projection(total: number): AgentProjection {
  const entries: AgentEntry[] = Array.from({ length: total }, (_, i) => ({
    key: `agent-${i}`, origin: 'app_owned', parentThreadId: 'p', childThreadId: `child-${i}`, runId: `run-${i}`,
    driver: null, subagentId: null, title: `Agent ${i}`, task: null, providerInstanceId: null,
    model: null, effort: null, lifecycle: 'running', needsYou: i === 0, createdAt: 1,
    updatedAt: 1, summary: null, canOpen: true, canStop: true, canOpenDetail: true,
  } as unknown as AgentEntry))
  return {
    entries, counts: { total, running: total, needsYou: total ? 1 : 0, failed: 0, done: 0 },
    loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1,
  }
}

it.each([1, 3, 4, 12, 13, 30])('renders the %i-agent boundary', total => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const reveal = vi.fn(), stop = vi.fn(), all = vi.fn()
  try {
    flushSync(() => root.render(
      <V1Boundary>
        <AgentTimelineSection projection={projection(total)} onStopAll={stop} onViewAll={all} />
        <AgentRunningChip projection={projection(total)} onReveal={reveal} />
      </V1Boundary>,
    ))
    expect(host.querySelectorAll('[data-testid="agent-summary"]').length).toBe(total >= 4 ? 1 : 0)
    expect(host.querySelectorAll('[data-testid="agent-running-chip"]').length).toBe(total >= 4 ? 1 : 0)
    if (total >= 4) {
      const buttons = [...host.querySelectorAll('button')]
      flushSync(() => buttons.find(b => b.getAttribute('aria-expanded') === 'false')!.click())
      buttons.find(b => b.getAttribute('aria-label') === 'Stop all')!.click()
      buttons.find(b => b.textContent?.startsWith('View all'))!.click()
      buttons.find(b => b.dataset.testid === 'agent-running-chip')!.click()
      expect(stop).toHaveBeenCalledOnce()
      expect(all).toHaveBeenCalledOnce()
      expect(reveal).toHaveBeenCalledOnce()
      expect(host.querySelectorAll('[data-agent-row]').length).toBeLessThanOrEqual(12)
      expect(host.textContent).toContain('Waiting')
      expect(host.textContent).not.toMatch(/approve|answer/i)
    }
  } finally {
    root.unmount()
    host.remove()
  }
})

it('matches the direct v1 row at both container widths and opens the parent', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const open = vi.fn()
  const props = {
    provider: null, showInstanceBadge: false, modelLabel: 'Model', effortLabel: null,
    status: { status: 'running' as const, startedAt: null, completedAt: null }, onOpenParent: open,
  }
  try {
    flushSync(() => root.render(
      <V1Boundary>
        <div data-container style={{ containerType: 'inline-size', containerName: 'composer-surface', width: 700 }}>
          <ProviderSubagentBar {...props} />
        </div>
        <div data-container style={{ containerType: 'inline-size', containerName: 'composer-surface', width: 700 }}>
          <V1AgentInlineRow {...props} />
        </div>
      </V1Boundary>,
    ))
    const [direct, seam] = [...host.querySelectorAll<HTMLElement>('[data-container]')]
    expect(seam!.textContent).toBe(direct!.textContent)
    expect(seam!.querySelector('[role=status]')?.textContent).toContain('Model subagent: Working')
    expect(getComputedStyle(seam!.firstElementChild!.firstElementChild!).flexDirection).toBe('row')
    direct!.style.width = seam!.style.width = '400px'
    expect(getComputedStyle(seam!.firstElementChild!.firstElementChild!).flexDirection).toBe('column')
    expect(getComputedStyle(direct!.firstElementChild!.firstElementChild!).flexDirection).toBe('column')
    seam!.querySelector('button')!.click()
    expect(open).toHaveBeenCalledOnce()
  } finally {
    root.unmount()
    host.remove()
  }
})

it('opens the child agent from an inline row at wide and narrow widths', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const open = vi.fn()
  try {
    for (const width of [700, 320]) {
      flushSync(() => root.render(
        <V1Boundary style={{ width, containerType: 'inline-size', containerName: 'composer-surface' }}>
          <AgentTimelineSection projection={projection(1)} onOpen={open} />
        </V1Boundary>,
      ))
      const button = host.querySelector<HTMLButtonElement>('button[aria-label="Open agent"]')!
      expect(button).not.toBeNull()
      expect(host.textContent).not.toContain('Open parent')
      button.click()
    }
    expect(open).toHaveBeenCalledTimes(2)
    expect(open.mock.calls[0]![0].key).toBe('agent-0')
  } finally {
    root.unmount()
    host.remove()
  }
})

it('labels partial history as loaded rather than an exact total', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const all = vi.fn()
  try {
    const partial = { ...projection(2), counts: { ...projection(2).counts, total: 4 }, complete: false, nativeAgentsDropped: 20 }
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={partial} onViewAll={all} /></V1Boundary>))
    expect(host.querySelectorAll('[data-testid="agent-summary"]')).toHaveLength(1)
    expect(host.textContent).toContain('2 subagents loaded')
    expect(host.textContent).toContain('history partial')
    expect(host.textContent).not.toContain('+20 older')
    expect(host.textContent).not.toContain('+20')
    expect(host.textContent).not.toContain('22 subagents')
    const view = [...host.querySelectorAll('button')].find(b => b.textContent === 'View all 2 loaded')!
    view.click()
    expect(all).toHaveBeenCalledOnce()
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...partial, nativeAgentsDropped: 0 }} /></V1Boundary>))
    expect(host.textContent).toContain('partial')
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...projection(4), complete: true, nativeAgentsDropped: 0 }} onViewAll={all} /></V1Boundary>))
    expect(host.textContent).toContain('4 subagents')
    expect(host.textContent).toContain('View all 4')
    expect(host.textContent).not.toContain('loaded')
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...projection(0), complete: false, nativeAgentsDropped: 9 }} /></V1Boundary>))
    expect(host.textContent).toContain('0 subagents loaded')
    expect(host.textContent).toContain('history partial')
    expect(host.textContent).not.toContain('+9 older')
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...projection(1), complete: false, nativeAgentsDropped: 20 }} /></V1Boundary>))
    expect(host.textContent).toContain('1 subagent loaded')
  } finally {
    root.unmount()
    host.remove()
  }
})

it('does not show an empty partial summary before any agent is known', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...projection(0), complete: false, nativeAgentsDropped: 0 }} /></V1Boundary>))
    expect(host.querySelector('[data-testid="agent-summary"]')).toBeNull()
  } finally {
    root.unmount()
    host.remove()
  }
})

it('virtualizes uncapped attention rows and hides unavailable actions', async () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const p = projection(30)
  const entries = p.entries.map(a => ({ ...a, needsYou: true }))
  try {
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...p, entries, counts: { ...p.counts, needsYou: 30 } }} /></V1Boundary>))
    expect(host.textContent).not.toContain('Stop all')
    expect(host.textContent).not.toContain('View all')
    flushSync(() => host.querySelector<HTMLButtonElement>('[aria-expanded=false]')!.click())
    expect(host.querySelectorAll('[data-agent-row]').length).toBeGreaterThan(0)
    expect(host.querySelectorAll('[data-agent-row]').length).toBeLessThan(30)
    const dot = host.querySelector<HTMLElement>('[data-agent-row] span[data-needs-you-dot]')!
    expect(signalOf(dot)).toBe('needs-you')
    const scroll = [...host.querySelectorAll<HTMLElement>('div')].find(node => node.scrollHeight > node.clientHeight && getComputedStyle(node).overflowY === 'auto')!
    expect(scroll).toBeDefined()
    scroll.scrollTop = scroll.scrollHeight
    scroll.dispatchEvent(new Event('scroll'))
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))
    expect(host.querySelector('[data-agent-row="agent-29"]')).not.toBeNull()
    expect(host.querySelectorAll('[data-agent-row]').length).toBeLessThan(30)
  } finally {
    root.unmount()
    host.remove()
  }
})

it('activates the named disclosure and chip from the keyboard', async () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const reveal = vi.fn()
  try {
    flushSync(() => root.render(
      <V1Boundary>
        <AgentTimelineSection projection={projection(4)} />
        <AgentRunningChip projection={projection(4)} onReveal={reveal} />
      </V1Boundary>,
    ))
    const disclosure = host.querySelector<HTMLButtonElement>('[data-testid="agent-summary"] button')!
    expect(disclosure.textContent).toContain('4 subagents')
    expect(disclosure.getAttribute('aria-expanded')).toBe('false')
    disclosure.focus()
    await userEvent.keyboard('{Enter}')
    expect(disclosure.getAttribute('aria-expanded')).toBe('true')
    await userEvent.keyboard(' ')
    expect(disclosure.getAttribute('aria-expanded')).toBe('false')
    const chip = host.querySelector<HTMLButtonElement>('[data-testid="agent-running-chip"]')!
    expect(chip.getAttribute('aria-label')).toBe('4 running, 1 need you; show agents')
    chip.focus()
    await userEvent.keyboard('{Enter}')
    await userEvent.keyboard(' ')
    expect(reveal).toHaveBeenCalledTimes(2)
    for (const container of [disclosure, chip]) {
      const dot = container.querySelector<HTMLElement>('span[data-needs-you-dot]')!
      expect(signalOf(dot)).toBe('needs-you')
    }
  } finally {
    root.unmount()
    host.remove()
  }
})

it('keeps narrow inline names visible and elapsed labels on one line', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const p = projection(4)
  const first = { ...p.entries[0]!, title: 'Investigate build errors', model: 'GPT-6', effort: 'High' }
  try {
    flushSync(() => root.render(
      <V1Boundary style={{ width: 320, padding: 16, containerType: 'inline-size', containerName: 'composer-surface' }}>
        <AgentTimelineSection projection={{ ...p, entries: [first], counts: { ...p.counts, total: 1 } }} onOpen={() => {}} />
      </V1Boundary>,
    ))
    const title = [...host.querySelectorAll<HTMLElement>('span')].find(node => node.textContent === first.title)!
    expect(title.getBoundingClientRect().width).toBeGreaterThan(0)
    expect(title.getBoundingClientRect().width).toBeGreaterThan(60)
    flushSync(() => root.render(
      <V1Boundary style={{ width: 320, padding: 16, containerType: 'inline-size', containerName: 'composer-surface' }}>
        <AgentTimelineSection projection={p} expanded />
      </V1Boundary>,
    ))
    const row = host.querySelector<HTMLElement>('[data-agent-row]')!
    const time = row.querySelector<HTMLElement>('.tabular-nums')!
    expect(getComputedStyle(time).whiteSpace).toBe('nowrap')
    expect(time.getBoundingClientRect().height).toBeLessThan(25)
  } finally {
    root.unmount()
    host.remove()
  }
})

it('renders provider glyphs for subagents and keeps the main bot face only when no provider metadata is set', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const bot = { role: 'member', face: { shape: 'round', color: 'clay', goat: false } } as BotProfile
  const p = projection(1)
  try {
    // Non-main bot subagents render a provider glyph avatar with status dot instead of a bot face.
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={p} bot={bot} /></V1Boundary>))
    expect(host.querySelector('[data-agent-avatar="waiting"] [data-provider-fallback="unknown"]')?.textContent).toBe('?')
    expect(host.querySelector('[data-agent-avatar-status="waiting"]')).not.toBeNull()
    expect(host.querySelector('[data-bot-face]')).toBeNull()
    expect(host.querySelector('span[data-needs-you-dot]')).not.toBeNull()

    // Main bot threads without providerInstanceId/provider/driver keep the main bot face.
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={p} bot={{ ...bot, role: 'main' }} /></V1Boundary>))
    expect(host.querySelector('[data-bot-face="waiting"] svg')).not.toBeNull()
    expect(host.querySelector('[data-agent-avatar]')).toBeNull()

    // Once provider metadata is present, even a main bot child uses the provider glyph.
    const withProvider = { ...p.entries[0]!, providerInstanceId: 'codex' }
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...p, entries: [withProvider] }} bot={{ ...bot, role: 'main' }} /></V1Boundary>))
    expect(host.querySelector('[data-agent-avatar="waiting"] [data-provider-fallback="codex"] svg')).not.toBeNull()
    expect(host.querySelector('[data-bot-face]')).toBeNull()

    // Without a bot, fallback provider glyph renders with status indicator.
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={p} /></V1Boundary>))
    expect(host.querySelector('[data-agent-avatar="waiting"] [data-provider-fallback="unknown"]')?.textContent).toBe('?')
    expect(host.querySelector('[data-bot-face]')).toBeNull()

    // Native subagents render their driver glyph before provider metadata loads.
    const native = { ...p.entries[0]!, origin: 'provider_native' as const, driver: 'codex' }
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...p, entries: [native] }} /></V1Boundary>))
    expect(host.querySelector('[data-provider-fallback="codex"] svg')).not.toBeNull()

    // Expanded mixed list: native row uses driver glyph, remaining main-bot rows without provider use main bot face.
    const many = projection(4)
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...many, entries: [native, ...many.entries.slice(1)] }} bot={{ ...bot, role: 'main' }} expanded /></V1Boundary>))
    expect(host.querySelectorAll('[data-provider-fallback="codex"] svg').length).toBeGreaterThan(0)
    expect(host.querySelector('[data-agent-row="agent-1"] [data-bot-face] svg')).not.toBeNull()
  } finally {
    root.unmount()
    host.remove()
  }
})

it('prioritizes attention and failures once for large lists', () => {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const p = projection(13)
  const attention = { ...p.entries[0]!, lifecycle: 'failed' as const, needsYou: true }
  const finished = { ...p.entries[12]!, lifecycle: 'done' as const, needsYou: false }
  const entries = [attention, attention, ...p.entries.slice(1, 12), finished]
  try {
    flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={{ ...p, entries, counts: { ...p.counts, failed: 1, done: 1 } }} expanded /></V1Boundary>))
    expect(host.querySelectorAll('[data-agent-row="agent-0"]')).toHaveLength(1)
    expect(host.textContent).not.toContain('Done · 1')
  } finally {
    root.unmount()
    host.remove()
  }
})

it('hides outcomes for replacement runs, including late responses', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  let finish!: (value: { key: string; status: 'stopped' }[]) => void
  const stop = vi.fn(() => new Promise<{ key: string; status: 'stopped' }[]>(resolve => { finish = resolve }))
  const initial = projection(4)
  const replacement = { ...initial, entries: initial.entries.map((entry, i) => i === 0 ? { ...entry, runId: 'replacement' } : entry) }
  const render = (p: AgentProjection) => flushSync(() => root.render(<V1Boundary><AgentTimelineSection projection={p} stopAgents={stop} /></V1Boundary>))
  try {
    render(initial)
    flushSync(() => host.querySelector<HTMLButtonElement>('[aria-label="Stop all"]')!.click())
    render(replacement)
    finish(initial.entries.map(entry => ({ key: entry.key, status: 'stopped' })))
    await vi.waitFor(() => expect(host.querySelector('[role="status"]')?.textContent).toContain('agent-1: stopped'))
    expect(host.querySelector('[role="status"]')?.textContent).not.toContain('agent-0: stopped')
    render(initial)
    await vi.waitFor(() => expect(host.querySelector('[role="status"]')?.textContent).not.toContain('agent-0: stopped'))
    flushSync(() => host.querySelector<HTMLButtonElement>('[aria-label="Stop all"]')!.click())
    finish(initial.entries.map(entry => ({ key: entry.key, status: 'stopped' })))
    await vi.waitFor(() => expect(host.querySelector('[role="status"]')?.textContent).toContain('agent-0: stopped'))
    render(replacement)
    expect(host.querySelector('[role="status"]')?.textContent).not.toContain('agent-0: stopped')
  } finally { root.unmount(); host.remove() }
})

it('renders cleaned task titles and captures the requested agent states', async () => {
  const { page } = await import('vitest/browser')
  await page.viewport(900, 700)
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const base = projection(5)
  const entries = base.entries.map((a, i) => ({ ...a, title: `Subagent: Agent ${i + 1}`, task: '[CXC-SUBAGENT-SCOPE] This is one bounded delegated task...\n\nName the prime 5.', needsYou: false, lifecycle: 'done' as const, createdAt: Date.now() - 72000, updatedAt: Date.now() - 60000 }))
  const done = { ...base, entries, counts: { ...base.counts, running: 0, needsYou: 0, done: 5 } }
  const render = (p: AgentProjection, expanded = false) => flushSync(() => root.render(<V1Boundary style={{ width: 700, padding: 24, background: 'white' }}><AgentTimelineSection projection={p} expanded={expanded} onViewAll={() => {}} onOpen={() => {}} /></V1Boundary>))
  try {
    render({ ...done, entries: entries.slice(0, 1), counts: { ...done.counts, total: 1, done: 1 } })
    expect(host.textContent).toContain('Name the prime 5.')
    expect(host.textContent).not.toContain('CXC-SUBAGENT-SCOPE')
    await page.screenshot({ element: host, path: '../../../.vitest/rows-one.png' })
    render(done)
    expect(host.textContent).toContain('Ran 5 subagents · ✓ completed')
    expect(host.textContent).not.toContain('Done · 5')
    await page.screenshot({ element: host, path: '../../../.vitest/rows-done.png' })
    const running = { ...done, entries: entries.map((a, i) => i < 2 ? { ...a, lifecycle: 'running' as const } : a), counts: { ...done.counts, running: 2, done: 3 } }
    render(running)
    expect(host.textContent).toContain('2 working')
    await page.screenshot({ element: host, path: '../../../.vitest/rows-running.png' })
    render(running, true)
    expect(host.querySelectorAll('[data-agent-row]')).toHaveLength(5)
    await page.screenshot({ element: host, path: '../../../.vitest/rows-expanded.png' })
  } finally { root.unmount(); host.remove() }
})
