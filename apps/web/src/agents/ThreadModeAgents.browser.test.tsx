import { createRoot } from 'react-dom/client'
import { useState } from 'react'
import { expect, it, vi } from 'vitest'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { HostProvider } from '../host/HostProvider.tsx'
import { HostClient } from '../host/client.ts'
import { memoryStorage } from '../host/outbox.ts'
import { page, userEvent } from 'vitest/browser'
import { withWorkerGraph } from '../host/demoWorkerGraph.ts'
import { demoWorld } from '../host/demoWorld.ts'
import { blankCard, FakeHost, item, line } from '../host/fakeHost.ts'
import type { Transport } from '../host/transport.ts'
import { ThreadColumn, ThreadMode } from '../threads/ThreadMode.tsx'
import { DEFAULT_UI, type UiState } from '../ui-state/uiState'
import { useRightPanelStore } from '../rightPanelStore'
import { rightPanelThreadRef } from '../rightPanel/V1ThreadRightPanel'
import { reopenClosedRightPanelView } from '../rightPanel/reopenClosedTab'

async function mount(count: number | "graph", full = false, mixed = false, sidebarFixture = false) {
  useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer'))
  const world = demoWorld()
  const graph = count === "graph"
  if (graph) withWorkerGraph(world)
  const parent = world.threads[graph ? 't-coordinator' : 't-reviewer']!
  if (sidebarFixture) {
    const at = parent.card.updatedAt
    const owner = blankCard('sidebar-owner', 'user', 'Sidebar coordinator', at, { botId: null, parent: null, model: 'test', cwd: '/demo' })
    const child = blankCard('sidebar-child', 'worker', 'Sidebar worker', at, { botId: null, parent: { threadId: owner.id, byItemId: 'item' }, model: 'test', cwd: '/demo' })
    world.threads[owner.id] = { card: { ...owner, status: 'running' }, lines: [] }
    world.threads[child.id] = { card: { ...child, status: 'running' }, lines: [] }
  }
  for (const [id, thread] of Object.entries(world.threads)) {
    if (!graph && thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  }
  if (!graph) parent.card = { ...parent.card, children: { total: count, running: count } }
  for (let i = 0; !graph && i < count; i++) {
    const id = `integration-agent-${i}`
    const card = blankCard(id, 'worker', `Integration agent ${i}`, parent.card.updatedAt,
      { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: `item-${i}` }, model: 'test', cwd: '/demo' })
    world.threads[id] = { card: { ...card, status: count === 5 && i >= 2 ? 'idle' : i === 0 ? 'needs_you' : 'running', activeRunId: count === 5 && i >= 2 ? null as unknown as string : `run-${i}`, ...(count === 5 && i >= 2 ? { latestRunOutcome: 'completed' as const } : {}),
      ...(i === 0 ? { needsYou: { kind: 'approval', summary: 'Needs attention' } } : {}) }, lines: [
      line(1, parent.card.updatedAt, { type: 'thread.created', kind: card.kind, title: card.title, projectId: null, botId: card.botId, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }),
      line(2, parent.card.updatedAt, { type: 'run.started', runId: `run-${i}`, inputIds: [], generation: 1, engineRef: null }),
      line(3, parent.card.updatedAt, { type: 'item.completed', runId: `run-${i}`, engineLocator: null, item: item(id, `run-${i}`, `answer-${i}`, parent.card.updatedAt, { type: 'assistant_message', messageId: `message-${i}`, text: `Child transcript ${i}`, streaming: false }) }),
    ] }
  }
  if (count === 30) {
    const at = parent.card.updatedAt
    const append = (id: string, body: Record<string, unknown> & { type: string }) => {
      parent.lines.push(line(parent.lines.length + 1, at, { type: 'item.completed', runId: 'run-r1', engineLocator: null,
        item: item(parent.card.id, 'run-r1', id, at, body as never) }))
    }
    append('native-duplicate', { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 'duplicate', providerInstanceId: 'codex', childThreadId: 'integration-agent-0', prompt: 'Duplicate agent', result: null })
    append('created-duplicate', { type: 'thread_created', targetThreadId: 'integration-agent-0', targetRunId: null, targetProviderInstanceId: 'codex', targetModel: 'test' })
    const added = parent.lines.splice(-2)
    const finish = parent.lines.findIndex(event => event.type === 'run.finished')
    parent.lines.splice(finish, 0, ...added)
    parent.lines = parent.lines.map((event, index) => ({ ...event, seq: index + 1 }))
    parent.card = { ...parent.card, appliedSeq: parent.lines.length }
  }
  if (count === 5) {
    const at = parent.card.updatedAt
    const items = Array.from({ length: 5 }, (_, i) => line(i + 1, at, { type: 'item.completed', runId: 'run-r1', engineLocator: null,
      item: item(parent.card.id, 'run-r1', `native-shot-${i}`, at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: `shot-${i}`, providerInstanceId: 'codex', childThreadId: `integration-agent-${i}`, prompt: `Review task ${i}`, result: i >= 2 ? 'Done' : null } as never) }))
    const finish = parent.lines.findIndex(event => event.type === 'run.finished')
    parent.lines.splice(finish, 0, ...items)
    parent.lines = parent.lines.map((event, index) => ({ ...event, seq: index + 1 }))
    parent.card = { ...parent.card, appliedSeq: parent.lines.length }
  }
  const fake = new FakeHost(world, { runStepMs: 60_000 })
  const transport: Transport = {
    get state() { return fake.state }, send: frame => fake.send(frame), close: () => fake.close(),
    onState: cb => fake.onState(cb),
    onFrame: cb => fake.onFrame(frame => {
      if (mixed && frame.type === 'command_result' && frame.ok && frame.value?.stopAgents) {
        cb({ ...frame, value: { ...frame.value, stopAgents: frame.value.stopAgents.map((result, index) => index === 0 ? { target: result.target, status: 'unsupported' } : index === 1 ? { target: result.target, status: 'failed' } : result) } })
      } else cb(frame.type === 'thread_caught_up' ? { ...frame, nativeAgents: [], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 } : frame)
    }),
  }
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div')
  host.style.cssText = 'height:700px;width:900px;display:flex'
  document.body.append(host)
  const root = createRoot(host)
  const open = vi.fn()
  function FullMode() {
    const [ui, setState] = useState<UiState>({ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id })
    return <ThreadMode ui={ui} setUi={patch => setState(current => ({ ...current, ...(typeof patch === 'function' ? patch(current) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />
  }
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
    {full ? <FullMode /> : <ThreadColumn card={parent.card} onStarted={open} />}
  </HostProvider>)
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[parent.card.id]?.caughtUp).toBe(true))
  return { host, root, client, open }
}

it('opens a local agent from the Agents panel into the main thread and loads its transcript', async () => {
  const { host, root, client } = await mount(1, true)
  try {
    const panel = await openAgentsFromDetails(host)
    const row = await vi.waitFor(() => {
      const button = panel.querySelector<HTMLButtonElement>('[aria-label="Details for Integration agent 0"]')
      expect(button).not.toBeNull()
      return button!
    })
    row.click()
    await vi.waitFor(() => expect(panel.textContent).toContain('Child transcript 0'))
    const fullView = await vi.waitFor(() => {
      const button = [...panel.querySelectorAll('button')].find(node => node.getAttribute('aria-label') === 'Full View' || node.textContent?.trim() === 'Full View')
      expect(button).toBeDefined()
      return button!
    })
    fullView.click()
    await vi.waitFor(() => expect(client.getSnapshot().state.threads['integration-agent-0']?.caughtUp).toBe(true))
    await vi.waitFor(() => expect(host.textContent).toContain('Child transcript 0'))
    expect(host.textContent).toContain('Integration agent 0')
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer')); client.close(); host.remove() }
})

async function openAgentsFromDetails(host: HTMLElement) {
  const toggle = await vi.waitFor(() => {
    const button = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')
    expect(button).not.toBeNull()
    return button!
  })
  if (document.querySelector('[data-thread-details-panel="inline"], [data-thread-details-panel="popover"]') === null) toggle.click()
  const openAgents = await vi.waitFor(() => {
    const dialog = document.querySelector('[data-thread-details-panel="inline"], [data-thread-details-panel="popover"]')
    const button = dialog?.querySelector<HTMLButtonElement>('[data-lineage-previous-open], [data-lineage-open-agents]') ?? undefined
    expect(button).toBeDefined()
    return button!
  })
  openAgents.click()
  return await vi.waitFor(() => {
    const panel = document.querySelector<HTMLElement>('[aria-label="Agents"]')
    expect(panel).not.toBeNull()
    return panel!
  })
}

it('keeps only live workers in the graph and restores searchable history for 190 previous tasks', async () => {
  const { host, root, client } = await mount("graph", true)
  try {
    const panel = await openAgentsFromDetails(host)
    await vi.waitFor(() => expect(panel.querySelectorAll('button[data-worker]')).toHaveLength(10))
    expect(panel.querySelectorAll('button[data-context]')).toHaveLength(2)
    expect(panel.querySelectorAll('[data-agent-row]')).toHaveLength(0)
    expect(panel.textContent).toContain('Launched 2 · Subagents 6')
    expect(panel.textContent).toContain('190 past workers hidden')
    const stop = panel.querySelector<HTMLButtonElement>('button[aria-label="Stop this thread’s subagents"]')
    expect(stop).not.toBeNull()
    const graph = panel.querySelector<HTMLElement>('[data-worker-graph]')!
    const original = document.documentElement.style.fontSize
    try {
      for (const font of [original, '12px']) for (const width of [340, 384, 540]) {
        document.documentElement.style.fontSize = font
        graph.style.width = width + 'px'
        expect(Math.min(stop!.offsetWidth, stop!.offsetHeight)).toBeGreaterThanOrEqual(44)
        expect(graph.scrollWidth).toBe(graph.clientWidth)
      }
    } finally { document.documentElement.style.fontSize = original }
    graph.style.removeProperty('width')
    const parentOf = (title: string) => [...panel.querySelectorAll<HTMLButtonElement>('li button')].find(button => button.textContent?.includes(title))!
      .closest('ul')!.getAttribute('aria-label')
    expect(parentOf('Measure contrast')).toBe('Parent agent unavailable')
    expect(parentOf('Check narrow panels')).toBe('Review the desktop layout')
    expect(parentOf('Rebuild the Linux package')).toBe('Carry the open pull requests')
    expect(parentOf('Recheck the failing test')).toBe('Review the merged changes')
    expect(parentOf('Review the merged changes')).toBe('Carry the open pull requests')
    await expect.element(page.getByRole('button', { name: 'Open launched thread: Carry the open pull requests' })).toHaveAccessibleDescription(/Waiting/)
    await userEvent.click(page.getByRole('button', { name: 'Subagents only' }))
    expect(panel.querySelectorAll('button[data-worker]:not([data-context])')).toHaveLength(6)
    expect([...panel.querySelectorAll('button[data-worker="launch"]')].every(button => button.hasAttribute('data-context'))).toBe(true)
    expect(parentOf('Check narrow panels')).toBe('Review the desktop layout')
    expect(parentOf('Rebuild the Linux package')).toBe('Carry the open pull requests')
    const nested = page.getByRole('button', { name: 'Details for Check narrow panels' })
    await userEvent.click(nested)
    await vi.waitFor(() => expect(client.getSnapshot().state.threads.narrow?.caughtUp).toBe(true))
    await userEvent.click(page.getByRole('button', { name: 'Back', exact: true }))
    await expect.element(nested).toHaveFocus()
    await userEvent.click(page.getByRole('button', { name: 'Details for Review release notes' }))
    await expect.element(page.getByRole('group', { name: 'Agent navigation' })).toBeVisible()
    const stopped = await client.command({ type: 'stop_agents', threadId: 't-coordinator', targets: [{ kind: 'thread', threadId: 'notes', expectedRunId: 'notes' }] })
    expect(stopped).toMatchObject({ ok: true, value: { stopAgents: [{ status: 'stopped' }] } })
    await vi.waitFor(() => expect(panel.querySelectorAll('button[data-worker]:not([data-context])')).toHaveLength(5))
    await vi.waitFor(() => expect(panel.querySelector('[aria-label="Agent navigation"]')).toBeNull())
    await userEvent.click(page.getByRole('button', { name: 'Back', exact: true }))
    await userEvent.click(page.getByRole('button', { name: /past workers hidden/ }))
    const historyStop = panel.querySelector<HTMLButtonElement>('button[aria-label="Stop this thread’s subagents"]')!
    expect(Math.min(historyStop.offsetWidth, historyStop.offsetHeight)).toBeGreaterThanOrEqual(44)
    await userEvent.fill(page.getByRole('searchbox', { name: 'Filter agents' }), 'Build check 189')
    await expect.element(page.getByRole('button', { name: 'Details for Build check 189' })).toBeVisible()
    await userEvent.click(page.getByRole('button', { name: /Live Graph/ }))
    await userEvent.click(page.getByRole('button', { name: /past workers hidden/ }))
    await expect.element(page.getByRole('searchbox', { name: 'Filter agents' })).toBeVisible()
    useRightPanelStore.getState().closeSurface(rightPanelThreadRef('t-coordinator'), 'agents')
    await expect.element(page.getByRole('searchbox', { name: 'Filter agents' })).not.toBeInTheDocument()
    expect(reopenClosedRightPanelView(id => ({ known: id === 't-coordinator', hasWorkspace: true }))).toBe('t-coordinator')
    await expect.element(page.getByRole('searchbox', { name: 'Filter agents' })).toBeVisible()
    await userEvent.click(page.getByRole('button', { name: /Live Graph/ }))
    await userEvent.click(page.getByRole('button', { name: 'Open launched thread: Review the desktop layout' }))
    await vi.waitFor(() => expect(client.getSnapshot().state.threads.layout?.caughtUp).toBe(true))
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-coordinator')); client.close(); host.remove() }
})

it.each([0, 1, 3, 30])('integrates %i agents with the real thread column', async count => {
  const { host, root, client } = await mount(count)
  try {
    await vi.waitFor(() => expect(host.querySelector('[data-goat2-dock]')?.textContent).toContain('Merge PR #7712'))
    expect(host.querySelector('[data-testid="agent-summary"]')).toBeNull()
    expect(host.querySelectorAll('[data-goat2-composer] [data-agent-row]')).toHaveLength(0)
    expect(host.querySelector('[data-testid="agent-running-chip"]')).toBeNull()
    if (count >= 1) {
      await vi.waitFor(() => expect(host.querySelector('[data-composer-banner-drawer="true"]')).not.toBeNull())
      expect(host.textContent).not.toContain('View all')
    }
    if (count === 30) {
      const work = await vi.waitFor(() => {
        const button = [...host.querySelectorAll('button')].find(node => node.textContent?.includes('Worked for'))
        expect(button).toBeDefined()
        return button!
      })
      work.click()
      // The footer is gone, so v1's own inline subagent row (no longer filtered out) shows the spawned agent.
      await vi.waitFor(() => expect(host.textContent).toContain('Created thread'))
      expect(host.textContent).toContain('Subagent')
    }

  } finally { root.unmount(); client.close(); host.remove() }
})

it('shows mixed unsupported and failed stop outcomes through ThreadMode and HostClient', async () => {
  const { host, root, client } = await mount(4, true, true)
  try {
    const panel = await openAgentsFromDetails(host)
    ;[...panel.querySelectorAll('button')].find(button => button.getAttribute('aria-label') === 'Stop all' || button.textContent === 'Stop all')!.click()
    await vi.waitFor(() => expect(panel.textContent).toContain('unsupported'))
    expect(panel.textContent).toContain('failed')
    expect(panel.textContent).toContain('stopped')
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer')); client.close(); host.remove() }
})

it('stops all thirty distinct children through the real Agents panel', async () => {
  const { host, root, client } = await mount(30, true)
  const command = vi.spyOn(client, 'command')
  try {
    const panel = await openAgentsFromDetails(host)
    await vi.waitFor(() => expect(document.querySelector('[role="tab"][aria-label="Agents 30"]')).not.toBeNull())
    ;[...panel.querySelectorAll('button')].find(button => button.getAttribute('aria-label') === 'Stop all' || button.textContent === 'Stop all')!.click()
    await vi.waitFor(() => expect(panel.textContent).toContain('30 stopped'))
    await vi.waitFor(() => expect(panel.querySelectorAll('button[data-worker]')).toHaveLength(0))
    expect(panel.textContent).toContain('No active workers')
    await userEvent.click(page.getByRole('button', { name: 'View history', exact: true }))
    await expect.element(page.getByRole('searchbox', { name: 'Filter agents' })).toBeVisible()
    const call = command.mock.calls.find(([frame]) => frame.type === 'stop_agents')!
    expect(call).toBeDefined()
    const frame = call[0]
    if (frame.type !== 'stop_agents') throw new Error('expected stop_agents')
    expect(frame.targets).toHaveLength(30)
    expect(frame.targets).toEqual(expect.arrayContaining(Array.from({ length: 30 }, (_, i) => ({ kind: 'thread', threadId: `integration-agent-${i}`, expectedRunId: `run-${i}` }))))
    const response: { ok: boolean; value?: { stopAgents?: Array<{ status: string; target: unknown }> } } = await command.mock.results[command.mock.calls.indexOf(call)]!.value
    expect(response.value?.stopAgents).toHaveLength(30)
    expect(response.value?.stopAgents?.every(result => result.status === 'stopped')).toBe(true)
    expect(response.value?.stopAgents?.map(result => result.target)).toEqual(frame.targets)
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer')); client.close(); host.remove() }
})

it('stops all thirty distinct children through the mounted summary and demo host', async () => {
  const { host, root, client } = await mount(30, true)
  const command = vi.spyOn(client, 'command')
  try {
    const panel = await openAgentsFromDetails(host)
    const button = [...panel.querySelectorAll('button')].find(button => button.getAttribute('aria-label') === 'Stop all' || button.textContent === 'Stop all')!
    expect(button.disabled).toBe(false)
    button.click()
    await vi.waitFor(() => expect(command).toHaveBeenCalled())
    const call = command.mock.calls.find(([frame]) => frame.type === 'stop_agents')!
    expect(call).toBeDefined()
    const frame = call[0]
    if (frame.type !== 'stop_agents') throw new Error('expected stop_agents')
    expect(frame.threadId).toBe('t-reviewer')
    expect(frame.targets).toHaveLength(30)
    expect(frame.targets).toEqual(expect.arrayContaining(Array.from({ length: 30 }, (_, i) => ({ kind: 'thread', threadId: `integration-agent-${i}`, expectedRunId: `run-${i}` }))))
    const response: { ok: boolean; value?: { stopAgents?: Array<{ status: string; target: unknown }> } } = await command.mock.results[command.mock.calls.indexOf(call)]!.value
    expect(response.ok).toBe(true)
    expect(response.value?.stopAgents).toHaveLength(30)
    expect(response.value?.stopAgents?.every(result => result.status === 'stopped')).toBe(true)
    expect(response.value?.stopAgents?.map(result => result.target)).toEqual(frame.targets)
    await vi.waitFor(() => expect(panel.textContent).toContain('30 stopped'))
  } finally { root.unmount(); client.close(); host.remove() }
})

it('renders five subagents in the v1 timeline group without a footer summary', async () => {
  const { host, root, client } = await mount(5, true)
  try {
    await vi.waitFor(() => expect(host.textContent).toContain('Merge PR #7712'))
    const work = [...host.querySelectorAll('button')].find(node => node.textContent?.includes('Worked for'))
    if (work) work.click()
    await vi.waitFor(() => expect(host.querySelector('[data-subagent-group]')).not.toBeNull())
    expect(host.querySelector('[data-subagent-group]')?.textContent).toContain('Ran 5 agents')
    expect(host.querySelector('[data-testid="agent-summary"]')).toBeNull()

  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer')); client.close(); host.remove() }
})
