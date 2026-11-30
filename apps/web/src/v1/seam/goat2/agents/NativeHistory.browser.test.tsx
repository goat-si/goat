import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost, item, line } from '../../../../host/fakeHost'
import type { Transport } from '../../../../host/transport'
import type { ClientFrame, HostFrame } from '../../../../host/wire'
import { ThreadMode } from '../../../../threads/ThreadMode'
import { DEFAULT_UI } from '../../../../ui-state/uiState'
import { useRightPanelStore } from '../../../rightPanelStore'
import { rightPanelThreadRef } from '../rightPanel/V1ThreadRightPanel'

async function fixture() {
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  const id = parent.card.id, at = parent.card.updatedAt
  parent.card = { ...parent.card, children: { total: 0, running: 0 }, appliedSeq: 301 }
  parent.lines = [line(301, at, { type: 'run.finished', runId: 'other', outcome: 'completed' })]
  const records = Array.from({ length: 300 }, (_, i) => {
    const n = i + 1
    const agent = item(id, 'run', `item-${n}`, at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: `native-${n}`, providerInstanceId: 'codex', childThreadId: null, prompt: `Task ${n}`, result: null } as never)
    return line(n, at, { type: 'item.completed', runId: 'run', engineLocator: null, item: agent })
  })
  const nativeAgents = records.slice(44).map((_, i) => { const n = i + 45; return { driver: 'codex', subagentId: `native-${n}`, runId: 'run', status: 'completed', itemId: `item-${n}`, firstSeq: n, lastSeq: n, firstAt: at, lastAt: at, title: `Native ${n}` } })
  const fake = new FakeHost(world)
  const requests: Extract<ClientFrame, { type: 'read_page' }>[] = []
  let deliver: (frame: HostFrame) => void = () => {}
  const transport: Transport = { get state() { return fake.state }, send: frame => { if (frame.type === 'read_page') requests.push(frame); else fake.send(frame) }, close: () => fake.close(), onState: cb => fake.onState(cb), onFrame: cb => { deliver = cb; return fake.onFrame(frame => cb(frame.type === 'thread_caught_up' && frame.threadId === id ? { ...frame, nativeAgents, nativeAgentsFrom: 45, nativeAgentsTruncated: 44 } : frame)) } }
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host)
  const root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: 'threads', threadId: id }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>)
  await vi.waitFor(() => expect(host.querySelector('[aria-label="Toggle thread details panel"]')).not.toBeNull())
  ;host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!.click()
  const previous = await vi.waitFor(() => {
    const button = [...document.querySelectorAll('button')].find(node => node.textContent?.includes('Previous agents'))
    expect(button).toBeDefined()
    return button!
  })
  previous.click()
  await vi.waitFor(() => expect(requests).toHaveLength(1))
  const answer = (index: number, start: number, end: number, hasMore: boolean) => deliver({ type: 'page', reqId: requests[index]!.reqId, threadId: id, lines: records.slice(start - 1, end), hasMore })
  const fail = (index: number) => deliver({ type: 'error', reqId: requests[index]!.reqId, code: 'not_available', message: 'temporary' })
  return { client, host, root, requests, answer, fail, cleanup: () => { root.unmount(); useRightPanelStore.getState().removeThread(rightPanelThreadRef(id)); client.close(); host.remove() } }
}

it('retries failed history and restores exact counts without loading transcript', async () => {
  const f = await fixture()
  try {
    const view = f.client.getSnapshot().state.threads['t-reviewer']
    f.fail(0)
    await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('temporary'))
    await userEvent.click(page.getByRole('button', { name: 'Retry history' }))
    await vi.waitFor(() => expect(f.requests).toHaveLength(2))
    f.answer(1, 101, 300, true)
    await vi.waitFor(() => expect(f.requests).toHaveLength(3))
    f.answer(2, 1, 100, false)
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('Agents 300'))
    expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('300 shown of 300 represented')
    expect(f.client.getSnapshot().state.threads['t-reviewer']).toBe(view)
    expect(f.requests).toHaveLength(3)
  } finally { f.cleanup() }
})

it('recovers more than 256 native agents through the visible panel without loading old transcript', async () => {
  const f = await fixture()
  try {
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('Agents 256 loaded'))
    expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('history partial')
    expect(f.requests[0]).toMatchObject({ before: 301, limit: 256 })
    expect(f.requests).toHaveLength(1)
    const view = f.client.getSnapshot().state.threads['t-reviewer']
    f.answer(0, 101, 300, true)
    await vi.waitFor(() => expect(f.requests).toHaveLength(2))
    expect(f.requests[1]).toMatchObject({ before: 101, limit: 256 })
    expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('history partial')
    f.answer(1, 1, 100, false)
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('Agents 300'))
    expect(document.querySelector('[aria-label="Agents"]')?.textContent).not.toContain('history partial')
    expect(f.client.getSnapshot().state.threads['t-reviewer']).toBe(view)
    await userEvent.fill(page.getByRole('textbox', { name: 'Search agents' }), 'Task 1')
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('111 shown of 300 represented'))
    expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('Task 1')
    expect(f.requests).toHaveLength(2)
  } finally { f.cleanup() }
})

it('stops paging when the Agents tab closes and ignores a late page', async () => {
  const f = await fixture()
  try {
    await userEvent.click(page.getByRole('button', { name: 'Close Agents 256' }))
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')).toBeNull())
    f.answer(0, 101, 300, true)
    await Promise.resolve(); await Promise.resolve()
    expect(f.client.getSnapshot().state.threads['t-reviewer']?.caughtUp).toBe(true)
    expect(f.requests).toHaveLength(1)
  } finally { f.cleanup() }
})

it('cancels a retried page when the Agents tab closes', async () => {
  const f = await fixture()
  try {
    f.fail(0)
    await userEvent.click(await page.getByRole('button', { name: 'Retry history' }))
    await vi.waitFor(() => expect(f.requests).toHaveLength(2))
    await userEvent.click(page.getByRole('button', { name: 'Close Agents 256' }))
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')).toBeNull())
    f.answer(1, 101, 300, true)
    await vi.waitFor(() => expect(f.requests).toHaveLength(2))
  } finally { f.cleanup() }
})
