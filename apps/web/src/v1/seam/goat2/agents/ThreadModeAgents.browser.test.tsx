import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { HostProvider } from '../../../../host/HostProvider.tsx'
import { HostClient } from '../../../../host/client.ts'
import { memoryStorage } from '../../../../host/outbox.ts'
import { demoWorld } from '../../../../host/demoWorld.ts'
import { blankCard, FakeHost, item, line } from '../../../../host/fakeHost.ts'
import type { Transport } from '../../../../host/transport.ts'
import { ThreadColumn, ThreadMode } from '../../../../threads/ThreadMode.tsx'
import { DEFAULT_UI } from '../../../../ui-state/uiState'
import { useRightPanelStore } from '../../../rightPanelStore'
import { rightPanelThreadRef } from '../rightPanel/V1ThreadRightPanel'

async function mount(count: number, full = false, mixed = false) {
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) {
    if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  }
  parent.card = { ...parent.card, children: { total: count, running: count } }
  for (let i = 0; i < count; i++) {
    const id = `integration-agent-${i}`
    const card = blankCard(id, 'worker', `Integration agent ${i}`, parent.card.updatedAt,
      { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: `item-${i}` }, model: 'test', cwd: '/demo' })
    world.threads[id] = { card: { ...card, status: i === 0 ? 'needs_you' : 'running', activeRunId: `run-${i}`,
      ...(i === 0 ? { needsYou: { kind: 'approval', summary: 'Needs attention' } } : {}) }, lines: [
      line(1, parent.card.updatedAt, { type: 'thread.created', kind: card.kind, title: card.title, projectId: null, botId: card.botId, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }),
      line(2, parent.card.updatedAt, { type: 'run.started', runId: `run-${i}`, inputIds: [], generation: 1, engineRef: null }),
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
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
    {full ? <ThreadMode ui={{ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /> : <ThreadColumn card={parent.card} onStarted={open} />}
  </HostProvider>)
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[parent.card.id]?.caughtUp).toBe(true))
  return { host, root, client, open }
}

it.each([0, 1, 3, 30])('integrates %i agents with the real thread column', async count => {
  const { host, root, client } = await mount(count)
  try {
    await vi.waitFor(() => expect(host.querySelector('[data-goat2-dock]')?.textContent).toContain('Merge PR #7712'))
    if (count) await vi.waitFor(() => expect(host.textContent).toContain(count >= 4 ? `${count} subagents` : 'Integration agent 0'))
    expect(host.querySelectorAll('[data-testid="agent-summary"]')).toHaveLength(count >= 4 ? 1 : 0)
    expect(host.querySelectorAll('[data-goat2-composer] [data-agent-row]')).toHaveLength(0)
    if (count) expect(host.querySelector('[data-needs-you-dot]')).not.toBeNull()
    else expect(host.querySelector('[data-testid="agent-running-chip"]')).toBeNull()
    if (count >= 4) expect(host.querySelector('[aria-label="Stop all"]')).not.toBeNull()
    if (count >= 4) expect(host.textContent).toContain(`View all ${count}`)
    else expect(host.textContent).not.toContain('View all')
    expect(host.querySelector('[data-goat2-dock]')?.textContent).toContain('Merge PR #7712')
    if (count >= 4) {
      const work = await vi.waitFor(() => {
        const button = [...host.querySelectorAll('button')].find(button => button.textContent?.includes('Worked for'))
        expect(button).toBeDefined()
        return button!
      }).catch(error => {
        console.error('DOM while waiting for Worked for:', host.innerHTML)
        throw error
      })
      work.click()
      await vi.waitFor(() => expect(host.textContent).toContain('Created thread'))
      expect(host.textContent).not.toContain('Duplicate agent')
      const chip = host.querySelector<HTMLButtonElement>('[data-testid="agent-running-chip"]')!
      expect(chip).not.toBeNull()
      chip.click()
      await vi.waitFor(() => expect(host.querySelector('[data-testid="agent-summary"] button[aria-expanded="true"]')).not.toBeNull())
      expect(host.querySelectorAll('[data-testid="agent-summary"] [data-agent-row]').length).toBeLessThanOrEqual(13)
    }
  } finally { root.unmount(); client.close(); host.remove() }
})

it('shows mixed unsupported and failed stop outcomes through ThreadMode and HostClient', async () => {
  const { host, root, client } = await mount(4, true, true)
  try {
    await vi.waitFor(() => expect(host.textContent).toContain('4 subagents'))
    ;host.querySelector<HTMLButtonElement>('[aria-label="Stop all"]')!.click()
    await vi.waitFor(() => expect(host.querySelector('[data-testid="agent-summary"] [role="status"]')?.textContent).toContain(': unsupported'))
    const status = host.querySelector('[data-testid="agent-summary"] [role="status"]')!.textContent!
    expect(status).toContain(': failed')
    expect(status).toContain(': stopped')
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer')); client.close(); host.remove() }
})

it('stops all thirty distinct children through the real Agents panel', async () => {
  const { host, root, client } = await mount(30, true)
  const command = vi.spyOn(client, 'command')
  try {
    await vi.waitFor(() => expect([...host.querySelectorAll('button')].some(b => b.textContent?.includes('View all 30'))).toBe(true))
    ;[...host.querySelectorAll('button')].find(b => b.textContent?.includes('View all 30'))!.click()
    const panel = await vi.waitFor(() => {
      const node = document.querySelector('[aria-label="Agents"]')
      expect(node).not.toBeNull()
      return node!
    })
    await vi.waitFor(() => expect(panel.textContent).toContain('Agents 30'))
    ;[...panel.querySelectorAll('button')].find(b => b.textContent === 'Stop all')!.click()
    await vi.waitFor(() => expect(panel.textContent).toContain('30 stopped'))
    const call = command.mock.calls.find(([frame]) => frame.type === 'stop_agents')!
    expect(call).toBeDefined()
    const frame = call[0]
    if (frame.type !== 'stop_agents') throw new Error('expected stop_agents')
    expect(frame.targets).toHaveLength(30)
    expect(frame.targets).toEqual(expect.arrayContaining(Array.from({ length: 30 }, (_, i) => ({ kind: 'thread', threadId: `integration-agent-${i}`, expectedRunId: `run-${i}` }))))
    const response = await command.mock.results[command.mock.calls.indexOf(call)]!.value
    expect(response.value?.stopAgents).toHaveLength(30)
    expect(response.value?.stopAgents?.every(result => result.status === 'stopped')).toBe(true)
    expect(response.value?.stopAgents?.map(result => result.target)).toEqual(frame.targets)
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef('t-reviewer')); client.close(); host.remove() }
})

it('stops all thirty distinct children through the mounted summary and demo host', async () => {
  const { host, root, client } = await mount(30)
  const command = vi.spyOn(client, 'command')
  try {
    await vi.waitFor(() => expect(host.textContent).toContain('30 subagents'))
    const button = host.querySelector<HTMLButtonElement>('[aria-label="Stop all"]')!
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
    const response = await command.mock.results[command.mock.calls.indexOf(call)]!.value
    expect(response.ok).toBe(true)
    expect(response.value?.stopAgents).toHaveLength(30)
    expect(response.value?.stopAgents?.every(result => result.status === 'stopped')).toBe(true)
    expect(response.value?.stopAgents?.map(result => result.target)).toEqual(frame.targets)
    await vi.waitFor(() => expect(host.querySelector('[data-testid="agent-summary"] [role="status"]')?.textContent?.match(/: stopped/g)).toHaveLength(30))
  } finally { root.unmount(); client.close(); host.remove() }
})
