// goat2_ts_agents_panel_render (owner bug 2026-12-05, Nightly 20261205.1): the right panel's subagent detail.
// Header: one formatted duration with a status (was "Kepler 2777s"), a subtitle that describes the agent (was
// "GOAT thread · <latest message>"), GOAT 1's find-bar pager ("2/4 ‹ ›", v1 ThreadFindBar.tsx:109-140 @ 916b5ccc1b2),
// and a Scroll to end pill that never sits on the timeline's text.
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import type { ServerProviderEntry } from '@goat2/contracts-rs'
import { HostProvider, loadHostFromLocation } from '../../../../host/HostProvider'
import { item, line } from '../../../../host/fakeHost'
import type { LogLine } from '../../../../host/wire'
import { AgentsSurface } from '../../../../agents/AgentsSurface'
import type { AgentDetailData } from '../../../../agents/AgentDetail'
import type { AgentEntry, AgentProjection } from '../../../../agents/model'
import { V1Boundary } from '../../V1Boundary'

const hostContext = await loadHostFromLocation()
const TASK = "Audit the right panel's Agents tab against GOAT 1 and list every visual difference."

function entry(key: string, patch: Partial<AgentEntry> = {}): AgentEntry {
  return {
    key, origin: 'app_owned', parentThreadId: 'parent', childThreadId: `child-${key}`, itemId: null, runId: `run-${key}`,
    driver: 'codex', subagentId: null, title: `[goat2_lane_${key}] audit`, task: TASK, providerInstanceId: 'codex',
    model: 'gpt-6.1-sol', effort: 'High', lifecycle: 'running', needsYou: false, createdAt: Date.now() - 2_777_000,
    updatedAt: Date.now(), summary: null, canOpen: true, canStop: true, canOpenDetail: true, ...patch,
  }
}

function projection(entries: AgentEntry[]): AgentProjection {
  return {
    entries,
    counts: { total: entries.length, running: entries.filter(e => e.lifecycle === 'running').length, needsYou: 0, failed: 0, done: 0 },
    loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1,
  }
}

const codex = { instanceId: 'codex', driver: 'codex', displayName: 'Codex', enabled: true } as unknown as ServerProviderEntry
const at = (n: number) => new Date(Date.parse('2026-12-05T08:00:00.000Z') + n * 1000).toISOString()

function longThread(threadId: string): LogLine[] {
  const lines: LogLine[] = [
    line(1, at(0), { type: 'input.accepted', inputId: 'in-1', from: { kind: 'user' }, mode: 'followup', text: TASK, clientRequestId: 'in-1' }),
    line(2, at(1), { type: 'run.started', runId: 'run-a', inputIds: ['in-1'], generation: 1, engineRef: null }),
  ]
  for (let i = 0; i < 40; i += 1) {
    lines.push(line(3 + i, at(2 + i), { type: 'item.completed', runId: 'run-a', engineLocator: null, item: item(threadId, 'run-a', `m-${i}`, at(2 + i), { type: 'assistant_message', messageId: `am-${i}`, text: `Step ${i + 1}: compared the next GOAT 1 file with the GOAT 2 panel and wrote down the difference.`, streaming: false }) }))
  }
  return lines
}

const cleanups: Array<() => void> = []
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup() })

async function mount(entries: AgentEntry[], activeKey: string, options: { width?: number; height?: number; lines?: (agent: AgentEntry) => LogLine[] } = {}) {
  const { width = 420, height = 720 } = options
  await page.viewport(1200, 900)
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  cleanups.push(() => { root.unmount(); host.remove() })
  const loadDetail = vi.fn(async (agent: AgentEntry): Promise<AgentDetailData> => ({
    kind: 'available', activity: null, finalResponse: null,
    thread: { lines: options.lines ? options.lines(agent) : [], streaming: {}, running: {}, streamKinds: {} },
  }))
  flushSync(() => root.render(
    <HostProvider value={hostContext}>
      <V1Boundary style={{ width, height, display: 'flex', flexDirection: 'column' }}>
        <AgentsSurface projection={projection(entries)} providers={[codex]} visible selectedAgentKey={activeKey}
          onOpenThread={() => {}} onOpenAgent={() => {}} sendMessage={async () => {}} loadDetail={loadDetail} />
      </V1Boundary>
    </HostProvider>,
  ))
  const header = () => host.querySelector<HTMLElement>('section[aria-label="Agent detail"] header')
  await vi.waitFor(() => expect(header()).not.toBeNull())
  return { host, header: () => header()! }
}

it('header: one formatted duration with a status, never raw seconds glued to the name (was "Kepler 2777s")', async () => {
  const { header } = await mount([entry('a')], 'a')
  const text = header().textContent ?? ''
  expect(text).not.toMatch(/\d{3,}s/)
  // The same clock and format as the list row and the timeline's "Working for 46m 17s" (v1 formatDuration).
  expect(text).toMatch(/Working\s*46m 1[78]s/)
})

it('subtitle: describes the agent (task title, role, provider, model, effort, machine) like GOAT 1, never only the latest message', async () => {
  const { header } = await mount([entry('a', { remotePeerLabel: 'mac-studio' })], 'a')
  const text = header().textContent ?? ''
  expect(text).toContain("Audit the right panel's Agents tab")
  for (const part of ['GOAT thread', 'Codex', 'gpt-6.1-sol', 'High', 'mac-studio']) expect(text).toContain(part)
})

it('pager: GOAT 1 find-bar order, position first and then Previous and Next ("2/4 ‹ ›")', async () => {
  const { header } = await mount([entry('a'), entry('b'), entry('c'), entry('d')], 'b')
  const group = header().querySelector<HTMLElement>('[role="group"][aria-label="Agent navigation"]')!
  const position = group.querySelector<HTMLElement>('[data-agent-stepper-position]')!
  expect(position.textContent).toBe('2/4')
  const children = Array.from(group.children)
  const previous = group.querySelector('button[aria-label="Previous agent"]')!
  const next = group.querySelector('button[aria-label="Next agent"]')!
  expect(children.indexOf(position)).toBeLessThan(children.indexOf(previous))
  expect(children.indexOf(previous)).toBeLessThan(children.indexOf(next))
})

it('Scroll to end: the pill never covers timeline text and stays clear of the composer', async () => {
  const { host } = await mount([entry('a')], 'a', { lines: agent => longThread(agent.childThreadId!) })
  const scroller = () => host.querySelector<HTMLElement>('section[aria-label="Agent detail"] .messages-timeline-scroll')
  const nextFrames = (count: number) =>
    new Promise<void>(resolve => {
      const step = (remaining: number) => {
        if (remaining <= 0) resolve()
        else requestAnimationFrame(() => step(remaining - 1))
      }
      step(count)
    })
  await vi.waitFor(async () => {
    const node = scroller()
    expect(node).not.toBeNull()
    expect(node!.dataset.timelineReady).toBe('true')
    expect(node!.scrollHeight).toBeGreaterThan(node!.clientHeight + 400)
    const atEnd = () => node!.scrollTop > 0 && node!.scrollHeight - node!.clientHeight - node!.scrollTop <= 2
    expect(atEnd()).toBe(true)
    const height = node!.scrollHeight
    await nextFrames(1)
    expect(atEnd()).toBe(true)
    expect(node!.scrollHeight).toBe(height)
    await nextFrames(1)
    expect(atEnd()).toBe(true)
    expect(node!.scrollHeight).toBe(height)
  }, { timeout: 6000 })
  const node = scroller()!
  node.dispatchEvent(new WheelEvent('wheel', { deltaY: -240, bubbles: true }))
  await nextFrames(2)
  const scrollBack = Math.max(300, Math.ceil(node.clientHeight) + 80)
  node.scrollTop = Math.max(0, node.scrollHeight - node.clientHeight - scrollBack)
  node.dispatchEvent(new Event('scroll', { bubbles: true }))
  await nextFrames(2)
  node.dispatchEvent(new Event('scroll', { bubbles: true }))
  await nextFrames(2)
  const pill = () => host.querySelector<HTMLButtonElement>('section[aria-label="Agent detail"] button[data-scroll-to-end]')
  await vi.waitFor(() => expect(pill()).not.toBeNull(), { timeout: 3000 })
  await nextFrames(2)
  const pillRect = pill()!.getBoundingClientRect()
  const viewport = node.getBoundingClientRect()
  const composer = host.querySelector<HTMLElement>('section[aria-label="Agent detail"] [data-chat-composer-main-surface="true"]')!.getBoundingClientRect()
  // Below the timeline's visible text, above the composer, centred on it.
  expect(pillRect.top).toBeGreaterThanOrEqual(viewport.bottom - 0.5)
  expect(pillRect.bottom).toBeLessThanOrEqual(composer.top)
  expect(Math.abs((pillRect.left + pillRect.right) / 2 - (composer.left + composer.right) / 2)).toBeLessThanOrEqual(1)
})
