import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { blankCard, FakeHost, item, line } from '../host/fakeHost'
import { ThreadMode } from '../threads/ThreadMode'
import { DEFAULT_UI, type UiState } from '../ui-state/uiState'
import type { Transport } from '../host/transport'
import { useRightPanelStore } from '../rightPanelStore'
import { rightPanelThreadRef } from './V1ThreadRightPanel'
import '../app.css'
import '../index.css'
import '../lift-entry.css'

it('shows only the right panel toggle when the panel is closed', async () => {
  await page.viewport(1440, 900)
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  const ref = rightPanelThreadRef(parent.card.id)
  useRightPanelStore.getState().removeThread(ref)
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host)
  const root = createRoot(host)
  function App() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id })
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={patch => setUi(previous => ({ ...previous, ...(typeof patch === 'function' ? patch(previous) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    root.render(<App />)
    await vi.waitFor(() => expect(host.querySelector('[data-right-panel-toggle]')).not.toBeNull())
    expect(host.querySelectorAll('[aria-label="Toggle right panel"]')).toHaveLength(1)
    expect(host.querySelector('[aria-label="Maximize panel"]')).toBeNull()
    expect(host.querySelector('[aria-label="Restore panel size"]')).toBeNull()
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(ref); client.close(); host.remove() }
})

// The details card opens inline beside a wide thread (37d850fe). With only running agents the Lineage section has no
// Previous agents row (30de067e, as GOAT 1 ThreadRelationshipsControl.tsx:221); its header Agents action opens the panel.
async function openAgentsFromDetails(host: HTMLElement) {
  const details = () => document.querySelector<HTMLElement>('[data-thread-details-panel="inline"], [data-thread-details-panel="popover"]')
  const toggle = await vi.waitFor(() => {
    const button = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')
    expect(button).not.toBeNull()
    return button!
  })
  if (details() === null) toggle.click()
  const openAgents = await vi.waitFor(() => {
    const button = details()?.querySelector<HTMLButtonElement>('[data-lineage-previous-open], [data-lineage-open-agents]')
    expect(button).toBeTruthy()
    return button!
  })
  openAgents.click()
  await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')).not.toBeNull())
  expect(document.querySelector('[data-thread-details-panel="popover"]')).toBeNull()
}

it('opens the Agents tab from thread details in the real thread frame', async () => {
  await page.viewport(1440, 900)
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  parent.card = { ...parent.card, children: { total: 2, running: 2 } }
  for (let i = 0; i < 2; i++) {
    const id = `details-child-${i}`
    const card = blankCard(id, 'worker', `Details agent ${i}`, parent.card.updatedAt, { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: `item-${i}` }, model: 'test', cwd: '/demo' })
    world.threads[id] = { card: { ...card, status: 'running', activeRunId: `run-${i}` }, lines: [] }
  }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host)
  const root = createRoot(host)
  const ref = rightPanelThreadRef(parent.card.id)
  function App() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id })
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={patch => setUi(previous => ({ ...previous, ...(typeof patch === 'function' ? patch(previous) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    root.render(<App />)
    await vi.waitFor(() => expect(host.querySelector('[aria-label="Toggle thread details panel"]')).not.toBeNull())
    if (document.querySelector('[data-thread-details-panel="inline"]') === null) host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!.click()
    await vi.waitFor(() => expect(document.querySelector('[data-thread-details-panel="inline"]')).not.toBeNull())
    const dialog = document.querySelector<HTMLElement>('[data-thread-details-panel="inline"]')!
    await vi.waitFor(() => expect(dialog.textContent).toContain('Lineage · 2 running'))
    expect(dialog.textContent).toContain('Details agent 0')
    expect(dialog.textContent).toContain('Details agent 1')
    expect(dialog.querySelector('[data-lineage-previous-group]')).toBeNull()
    expect(dialog.textContent).not.toMatch(/usage/i)
    await vi.waitFor(() => {
      const card = dialog.getBoundingClientRect()
      const composer = document.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!.getBoundingClientRect()
      const scroller = document.querySelector<HTMLElement>('.messages-timeline-scroll')!
      const lane = [...scroller.querySelectorAll<HTMLElement>('.chat-content-lane')].find(element => element.getBoundingClientRect().width > 0)!
      expect(composer.right).toBeLessThanOrEqual(card.left)
      expect(lane.getBoundingClientRect().right).toBeLessThanOrEqual(card.left)
    })
    const openAgents = dialog.querySelector<HTMLButtonElement>('[aria-label="Open Agents in right panel"]')!
    expect(openAgents).not.toBeNull()
    openAgents.click()
    await vi.waitFor(() => expect(document.querySelector('[role="tab"][aria-label="Agents 2"]')).not.toBeNull())
    expect(document.querySelector('[data-thread-details-panel="popover"]')).toBeNull()
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('Details agent 0'))
    const list = document.querySelector<HTMLElement>('[aria-label="Agents"]')!
    expect(list.textContent).toContain('Details agent 1')
    expect([...list.querySelectorAll('button')].map(button => `${button.getAttribute('aria-label')} ${button.textContent}`).join(' ')).not.toMatch(/answer|approve/i)
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(ref); client.close(); host.remove() }
})

it('keeps the sidebar mounted and preserves its scroll position when switching started threads', async () => {
  await page.viewport(1440, 900)
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  const other = blankCard('details-switch-other', 'worker', 'Details switch other', parent.card.updatedAt, { botId: null, parent: null, model: 'test', cwd: '/demo' })
  world.threads[other.id] = { card: other, lines: [] }
  for (let i = 0; i < 40; i += 1) {
    const card = blankCard(`details-switch-${i}`, 'worker', `Details switch ${i}`, parent.card.updatedAt, { botId: null, parent: null, model: 'test', cwd: '/demo' })
    world.threads[card.id] = { card, lines: [] }
  }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host)
  const root = createRoot(host)
  let switchTo = (_threadId: string) => {}
  function App() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id })
    switchTo = threadId => setUi(previous => ({ ...previous, threadId }))
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={patch => setUi(previous => ({ ...previous, ...(typeof patch === 'function' ? patch(previous) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} activityActive={false} /></HostProvider>
  }
  try {
    root.render(<App />)
    const sidebar = await vi.waitFor(() => {
      const element = host.querySelector<HTMLElement>('[data-thread-sidebar-list]')
      expect(element).not.toBeNull()
      return element!
    })
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[parent.card.id]?.caughtUp).toBe(true))
    const scroller = await vi.waitFor(() => {
      const element = [sidebar, ...sidebar.querySelectorAll<HTMLElement>('*')].find(node => node.scrollHeight > node.clientHeight && /auto|scroll/.test(getComputedStyle(node).overflowY))
      expect(element).toBeDefined()
      return element!
    })
    scroller.scrollTop = 120
    await vi.waitFor(() => expect(scroller.scrollTop).toBeGreaterThan(0))
    const scrollTop = scroller.scrollTop
    switchTo(other.id)
    await vi.waitFor(() => expect(host.querySelector(`[data-timeline="${other.id}"]`)).not.toBeNull())
    expect(host.querySelector('[data-thread-sidebar-list]')).toBe(sidebar)
    expect(scroller.isConnected).toBe(true)
    expect(scroller.scrollTop).toBe(scrollTop)
  } finally {
    root.unmount()
    useRightPanelStore.getState().removeThread(rightPanelThreadRef(parent.card.id))
    useRightPanelStore.getState().removeThread(rightPanelThreadRef(other.id))
    client.close()
    host.remove()
  }
})

it('opens the real Agents panel from thread details in ThreadMode', async () => {
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  parent.card = { ...parent.card, children: { total: 4, running: 4 } }
  for (let i = 0; i < 4; i++) {
    const id = `panel-child-${i}`
    const card = blankCard(id, 'worker', `Panel agent ${i}`, parent.card.updatedAt, { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: `item-${i}` }, model: 'test', cwd: '/demo' })
    const old = item(id, 'old-run', 'old-answer', parent.card.updatedAt, { type: 'assistant_message', messageId: 'old', text: 'Old run answer', phase: 'final_answer', streaming: false } as never)
    world.threads[id] = { card: { ...card, status: 'running', activeRunId: `run-${i}` }, lines: [line(1, parent.card.updatedAt, { type: 'item.completed', runId: 'old-run', engineLocator: null, item: old })] }
  }
  const fake = new FakeHost(world)
  let childSub = ''
  let deliver: Parameters<Transport['onFrame']>[0] = () => {}
  const transport: Transport = { get state() { return fake.state }, send: frame => { if (frame.type === 'subscribe_thread' && frame.threadId === 'panel-child-0') childSub = frame.subId; fake.send(frame) }, close: () => fake.close(), onState: cb => fake.onState(cb), onFrame: cb => { deliver = cb; return fake.onFrame(cb) } }
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host)
  const root = createRoot(host)
  const ref = rightPanelThreadRef(parent.card.id)
  try {
    function App() {
      const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id })
      return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={patch => setUi(previous => ({ ...previous, ...(typeof patch === 'function' ? patch(previous) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
    }
    root.render(<App />)
    await openAgentsFromDetails(host)
    await vi.waitFor(() => expect(document.querySelector('[role="tab"][aria-label="Agents 4"]')).not.toBeNull())
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agents"]')?.textContent).toContain('Panel agent'))
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Details for Panel agent 0"]')).not.toBeNull())
    document.querySelector<HTMLButtonElement>('[aria-label="Details for Panel agent 0"]')!.click()
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agent detail"]')?.textContent).toContain('Old run answer'))
    expect(document.querySelector('[aria-label="Agent detail"] [data-goat2-composer-editor="true"][aria-label^="Message "]')).not.toBeNull()
    const answer = item('panel-child-0', 'run-0', 'new-answer', parent.card.updatedAt, { type: 'assistant_message', messageId: 'new', text: 'New run answer', phase: 'final_answer', streaming: false } as never)
    deliver({ type: 'thread_event', subId: childSub, threadId: 'panel-child-0', line: line(2, parent.card.updatedAt, { type: 'item.completed', runId: 'run-0', engineLocator: null, item: answer }) })
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agent detail"]')?.textContent).toContain('New run answer'))
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(ref); client.close(); host.remove() }
})

it('opens native detail without a child and reads progress and result separately', async () => {
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  const at = parent.card.updatedAt
  const native = item(parent.card.id, 'run-r1', 'native-panel-item', at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 'native-panel', providerInstanceId: 'codex', childThreadId: null, prompt: 'Inspect files', progress: 'Reading files', result: 'Review complete' } as never)
  parent.lines.push(line(parent.lines.length + 1, at, { type: 'item.completed', runId: 'run-r1', engineLocator: null, item: native }))
  parent.card = { ...parent.card, children: { total: 0, running: 0 }, appliedSeq: parent.lines.length }
  const fake = new FakeHost(world)
  const transport: Transport = { get state() { return fake.state }, send: frame => fake.send(frame), close: () => fake.close(), onState: cb => fake.onState(cb), onFrame: cb => fake.onFrame(frame => cb(frame.type === 'thread_caught_up' ? { ...frame, nativeAgents: [], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 } : frame)) }
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host)
  const root = createRoot(host)
  const ref = rightPanelThreadRef(parent.card.id)
  function App() {
    const [ui, setUi] = useState<UiState>({ ...DEFAULT_UI, mode: 'threads', threadId: parent.card.id })
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={patch => setUi(previous => ({ ...previous, ...(typeof patch === 'function' ? patch(previous) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    root.render(<App />)
    await openAgentsFromDetails(host)
    await vi.waitFor(() => expect(document.querySelector('[data-worker-history]')).not.toBeNull())
    document.querySelector<HTMLButtonElement>('[data-worker-history]')!.click()
    const nativeRow = await vi.waitFor(() => {
      const button = document.querySelector<HTMLButtonElement>('[aria-label="Agents"] [aria-label^="Details for"]')
      expect(button).not.toBeNull()
      return button!
    })
    nativeRow.click()
    const work = await vi.waitFor(() => {
      const button = [...document.querySelectorAll<HTMLButtonElement>('[aria-label="Agent detail"] button')].find(node => node.textContent?.includes('Worked for'))
      expect(button).toBeTruthy()
      return button!
    })
    work.click()
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agent detail"]')?.textContent).toContain('Reading files'))
    expect(document.querySelector('[aria-label="Agent detail"]')?.textContent).toContain('Review complete')
    // GOAT 1 shows a provider-native subagent's ProviderSubagentBar where the composer goes ("Runs on its own" and its
    // status; ChatView.tsx:1821-1823, ProviderSubagentBar.tsx:66-68 @ 916b5ccc1b2), not a disabled composer.
    expect(document.querySelector('[aria-label="Agent detail"] [data-agent-provider-bar]')?.textContent).toContain('Runs on its own')
    expect(document.querySelector('[aria-label="Agent detail"] [data-goat2-composer]')).toBeNull()
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(ref); client.close(); host.remove() }
})
