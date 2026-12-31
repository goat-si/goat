import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { AgentDetail, agentName, type AgentDetailData } from './AgentDetail'
import type { AgentEntry } from './model'
import { line, item } from '../host/fakeHost'
import { HostProvider, loadHostFromLocation } from '../host/HostProvider'
import { V1Boundary } from '../V1Boundary'
import '../app.css'
import '../index.css'
import '../lift-entry.css'

const agent: AgentEntry = { key: 'child', origin: 'app_owned', parentThreadId: 'parent', childThreadId: 'child', itemId: null, runId: 'run', driver: 'codex', subagentId: null, title: 'Reviewer', task: 'Review the change', providerInstanceId: null, model: 'GPT', effort: null, lifecycle: 'done', needsYou: false, createdAt: Date.now(), updatedAt: Date.now(), summary: null, canOpen: true, canStop: false, canOpenDetail: true }
const at = '2026-11-30T00:00:00.000Z'
const lines = [
  line(1, at, { type: 'input.accepted', inputId: 'i', from: { kind: 'user' }, mode: 'followup', text: 'Review the change', clientRequestId: 'i' }),
  line(2, at, { type: 'run.started', runId: 'run', inputIds: ['i'], generation: 1, engineRef: null }),
  line(3, at, { type: 'item.completed', runId: 'run', engineLocator: null, item: item('child', 'run', 'a', at, { type: 'assistant_message', messageId: 'a', text: 'Review complete', streaming: false }) }),
  line(4, at, { type: 'run.finished', runId: 'run', outcome: 'completed' }),
]
const hostContext = await loadHostFromLocation()

// The details card opens inline beside a wide thread (37d850fe) and is a role=dialog popover only when narrow. With no
// finished agents the Lineage section has no Previous agents row (30de067e, as GOAT 1 ThreadRelationshipsControl.tsx:221);
// its header Agents action opens the panel.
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
  // The first open loads the Agents panel chunk before the region can mount.
  await expect.element(page.getByRole('region', { name: 'Agents', exact: true }), { timeout: 5000 }).toBeVisible()
}

it('renders a child transcript and sends its composer text to the child', async () => {
  await page.viewport(900, 700)
  const el = document.createElement('div'); document.body.append(el)
  const root = createRoot(el)
  const send = vi.fn(async () => {})
  let update!: (data: AgentDetailData) => void
  const load = vi.fn(async (_agent: AgentEntry, _signal: AbortSignal, onUpdate?: (data: AgentDetailData) => void): Promise<AgentDetailData> => {
    update = onUpdate!
    return { kind: 'available', activity: null, finalResponse: null, thread: { lines, streaming: {}, running: {}, streamKinds: {} } }
  })
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 750, height: 650, display: 'flex' }}><AgentDetail agent={agent} visible loadDetail={load} sendMessage={send} onBack={() => {}} onOpenThread={() => {}} /></V1Boundary></HostProvider>))
    await expect.element(page.getByText('Review complete')).toBeVisible()
    await expect.element(page.getByText('Review the change', { exact: true }).last()).toBeVisible()
    const editor = el.querySelector<HTMLElement>(`[data-goat2-composer-editor="true"][aria-label="Message ${agentName(agent)}"]`)!
    expect(editor).not.toBeNull()
    await userEvent.click(editor)
    await userEvent.type(editor, 'Check the tests')
    await userEvent.click(page.getByRole('button', { name: 'Send' }))
    expect(send).toHaveBeenCalledWith('child', 'Check the tests')
    flushSync(() => update({ kind: 'available', activity: null, finalResponse: null, thread: { lines: [...lines, line(5, at, { type: 'input.accepted', inputId: 'next', from: { kind: 'user' }, mode: 'followup', text: 'Check the tests', clientRequestId: 'next' }), line(6, at, { type: 'run.started', runId: 'run2', inputIds: ['next'], generation: 1, engineRef: null })], streaming: {}, running: {}, streamKinds: {} } }))
    await expect.element(page.getByText('Check the tests')).toBeVisible()
  } finally { root.unmount(); el.remove() }
})

it('shows the native prompt and result with a disabled composer', async () => {
  await page.viewport(900, 700)
  const el = document.createElement('div'); document.body.append(el)
  const root = createRoot(el)
  const native = { ...agent, origin: 'provider_native' as const, childThreadId: null, itemId: 'item' }
  try {
    flushSync(() => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 750, height: 650, display: 'flex' }}><AgentDetail agent={native} visible nativeMain loadDetail={async () => ({ kind: 'available', activity: null, task: 'Find the bug', finalResponse: 'Found the bug' })} onBack={() => {}} onOpenThread={() => {}} /></V1Boundary></HostProvider>))
    await expect.element(page.getByText('Found the bug')).toBeVisible()
    await expect.element(page.getByText('Find the bug')).toBeVisible()
    await expect.element(page.getByText('This subagent has finished')).toBeVisible()
    expect(el.querySelector('textarea')).toBeNull()
    await expect.element(page.getByText('Runs on its own')).toBeVisible()
    await expect.element(page.getByRole('button', { name: 'Open parent' })).toBeVisible()
  } finally { root.unmount(); el.remove() }
})

it('opens a GOAT child in the main thread view with the normal composer', async () => {
  const React = await import('react')
  const { HostClient } = await import('../host/client')
  const { memoryStorage } = await import('../host/outbox')
  const { demoWorld } = await import('../host/demoWorld')
  const { FakeHost, blankCard } = await import('../host/fakeHost')
  const { ThreadMode } = await import('../threads/ThreadMode')
  const { DEFAULT_UI } = await import('../ui-state/uiState')
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  const card = blankCard('child-nav', 'worker', 'Navigation child', at, { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: 'item' }, model: 'test', cwd: '/demo' })
  world.threads['child-nav'] = { card: { ...card, status: 'running', activeRunId: 'run' }, lines }
  parent.card = { ...parent.card, children: { total: 1, running: 1 } }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: 'test' })
  const el = document.createElement('div'); el.style.cssText = 'width:1200px;height:800px'; document.body.append(el)
  const root = createRoot(el)
  function App() {
    const [ui, setUi] = React.useState<typeof DEFAULT_UI>({ ...DEFAULT_UI, mode: 'threads' as const, threadId: parent.card.id })
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={patch => setUi(previous => ({ ...previous, ...(typeof patch === 'function' ? patch(previous) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    await page.viewport(1200, 1000)
    flushSync(() => root.render(<App />))
    await openAgentsFromDetails(el)
    const row = await vi.waitFor(() => { const found = document.querySelector<HTMLButtonElement>('[aria-label="Details for Navigation child"]'); expect(found).not.toBeNull(); return found! })
    row.click()
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agent detail"]')?.textContent).toContain('Review complete'))
    expect(el.querySelector('[data-chat-column]')?.textContent).not.toContain('Review complete')
    ;[...document.querySelectorAll<HTMLButtonElement>('[aria-label="Agent detail"] button')].find(button => button.getAttribute('aria-label') === 'Full View' || button.textContent === 'Full View')!.click()
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column]')?.textContent).toContain('Review complete'))
    expect(el.querySelector('[data-goat2-composer]')).not.toBeNull()
  } finally { root.unmount(); client.close(); el.remove() }
})

it('opens a native agent in the main column and returns to its parent', async () => {
  const { HostClient } = await import('../host/client')
  const { memoryStorage } = await import('../host/outbox')
  const { demoWorld } = await import('../host/demoWorld')
  const { FakeHost } = await import('../host/fakeHost')
  const { ThreadMode } = await import('../threads/ThreadMode')
  const { UiStore, useUi } = await import('../ui-state/uiState')
  const { bindUiHistory } = await import('../ui-state/history')
  const world = demoWorld()
  const parent = world.threads['t-reviewer']!
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id]
  // One finished turn with a long answer makes the parent timeline scrollable. Accepted follow-ups that no run takes
  // stay queued, and queued messages sit in the attached banner above the composer (GOAT 1 QueuedRunsControl /
  // ComposerBanner), outside this scroller. Keep it to one row: the timeline is a virtualized list whose first
  // [data-timeline-root] row is recycled when many rows exist, which would break the identity check below.
  parent.lines.push(line(parent.lines.length + 1, at, { type: 'input.accepted', inputId: 'scroll', from: { kind: 'user' }, mode: 'followup', text: 'Earlier message', clientRequestId: 'scroll' }))
  parent.lines.push(line(parent.lines.length + 1, at, { type: 'run.started', runId: 'scroll-run', inputIds: ['scroll'], generation: 1, engineRef: null }))
  parent.lines.push(line(parent.lines.length + 1, at, { type: 'item.completed', runId: 'scroll-run', engineLocator: null, item: item(parent.card.id, 'scroll-run', 'scroll-answer', at, { type: 'assistant_message', messageId: 'scroll-answer', text: Array.from({ length: 40 }, (_, i) => `Earlier answer ${i}`).join('\n\n'), streaming: false }) }))
  parent.lines.push(line(parent.lines.length + 1, at, { type: 'run.finished', runId: 'scroll-run', outcome: 'completed' }))
  const native = item(parent.card.id, 'run-r1', 'native-item', at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 'native', providerInstanceId: 'codex', childThreadId: null, prompt: 'Inspect files', progress: 'Reading files', result: 'Native review complete' } as never)
  parent.lines.push(line(parent.lines.length + 1, at, { type: 'item.completed', runId: 'run-r1', engineLocator: null, item: native }))
  parent.card = { ...parent.card, appliedSeq: parent.lines.length }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: 'test' })
  const el = document.createElement('div'); el.style.cssText = 'width:1200px;height:800px'; document.body.append(el)
  const root = createRoot(el)
  window.history.replaceState({}, '')
  const store = new UiStore({ mode: 'threads', threadId: parent.card.id }, null)
  const unbind = bindUiHistory(store)
  function App() {
    const [ui, setUi] = useUi(store)
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={setUi} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    await page.viewport(1200, 1000)
    flushSync(() => root.render(<App />))
    await openAgentsFromDetails(el)
    await userEvent.click(page.getByRole('button', { name: /past workers hidden/ }))
    const nextFrames = (n: number) =>
      new Promise<void>((resolve) => {
        const step = (k: number) => (k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1)))
        step(n)
      })
    const scrollTo150 = async () => {
      // Release follow and flush LegendList's 2-scroll preserved-end-anchor clear so
      // hiding/restoring the parent timeline cannot snap back to the bottom.
      scroller.dispatchEvent(new WheelEvent('wheel', { deltaY: -240, bubbles: true }))
      await nextFrames(2)
      scroller.scrollTop = 150
      scroller.dispatchEvent(new Event('scroll', { bubbles: true }))
      await nextFrames(2)
      scroller.scrollTop = 150
      scroller.dispatchEvent(new Event('scroll', { bubbles: true }))
      await nextFrames(2)
      await vi.waitFor(() => expect(scroller.scrollTop).toBe(150))
    }
    const scroller = await vi.waitFor(() => { const node = el.querySelector<HTMLElement>('.messages-timeline-scroll'); expect(node).not.toBeNull(); return node! })
    await document.fonts?.ready
    await vi.waitFor(() => {
      expect(scroller.dataset.timelineReady).toBe('true')
      expect(scroller.scrollHeight).toBeGreaterThan(scroller.clientHeight + 200)
    })
    await nextFrames(2)
    await scrollTo150()
    const button = await vi.waitFor(() => { const found = document.querySelector<HTMLButtonElement>('[aria-label^="Details for"]'); expect(found).not.toBeNull(); return found! })
    button.click()
    await vi.waitFor(() => expect(document.querySelector('[aria-label="Agent detail"]')?.textContent).toContain('Native review complete'))
    expect(store.get().nativeAgent).toBeFalsy()
    await scrollTo150()
    // Capture the mounted first [data-timeline-root] row after settling at scrollTop=150 (right before Full View)
    // so virtualized row recycling during the initial scroll-up from bottom does not mask real hide/restore identity.
    const timeline = await vi.waitFor(() => { const node = el.querySelector<HTMLElement>('[data-timeline-root]'); expect(node).not.toBeNull(); return node! })
    ;[...document.querySelectorAll<HTMLButtonElement>('[aria-label="Agent detail"] button')].find(button => button.getAttribute('aria-label') === 'Full View' || button.textContent === 'Full View')!.click()
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column]')?.textContent).toContain('Native review complete'))
    expect(el.querySelector('[data-chat-column]')?.textContent).toContain('Runs on its own')
    expect(el.querySelector('[data-thread-header]')?.textContent).toContain(parent.card.title)
    window.history.back()
    await vi.waitFor(() => expect(store.get().nativeAgent).toBeNull())
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column] [aria-label="Agent detail"]')).toBeNull())
    expect(el.querySelector('.messages-timeline-scroll')).toBe(scroller)
    expect(el.querySelector('[data-timeline-root]')).toBe(timeline)
    await vi.waitFor(() => expect(scroller.scrollTop).toBe(150))
    window.history.forward()
    await vi.waitFor(() => expect(store.get().nativeAgent?.parentThreadId).toBe(parent.card.id))
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column] [aria-label="Agent detail"]')).not.toBeNull())
    const back = [...el.querySelectorAll('button')].find(b => b.textContent?.includes('Open parent'))!
    back.click()
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column] [aria-label="Agent detail"]')).toBeNull())
    expect(scroller.scrollTop).toBe(150)
    window.history.back()
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column] [aria-label="Agent detail"]')).not.toBeNull())
    const crumb = [...el.querySelectorAll<HTMLButtonElement>('[data-thread-header] button')].find(b => b.textContent?.includes(parent.card.title))!
    expect(crumb).toBeDefined()
    crumb.click()
    await vi.waitFor(() => expect(el.querySelector('[data-chat-column] [aria-label="Agent detail"]')).toBeNull())
    expect(scroller.scrollTop).toBe(150)
  } finally { unbind(); root.unmount(); client.close(); el.remove() }
})

// Owner report 2026-12-11: an Antigravity native subagent that had answered its parent stayed "Working for 49m" with
// a live "Thinking" row under its final reply. The transcript draws live rows only while the agent's lifecycle runs:
// once the engine completes the subagent, the same transcript settles and keeps its reply.
it('a native subagent transcript shows live Working and Thinking rows only while the agent runs', async () => {
  await page.viewport(900, 700)
  const el = document.createElement('div'); document.body.append(el)
  const root = createRoot(el)
  const reply = 'Audit complete. The full findings table has been sent to the parent agent.'
  const running: AgentEntry = { ...agent, key: 'native:call_inv_done', origin: 'provider_native', driver: 'antigravity', childThreadId: null, itemId: 'item', lifecycle: 'running', canOpen: false, createdAt: Date.now() - 60_000 }
  const load = async (): Promise<AgentDetailData> => ({
    kind: 'available', activity: null, task: 'Audit the diff', finalResponse: null,
    subagentActivity: { truncated: false, steps: [
      { kind: 'input', at, text: 'Audit the diff' },
      { kind: 'model', at, text: 'Sending the report.', tools: ['send_message'] },
      { kind: 'tool_output', at, tools: ['send_message'], text: 'sent' },
      { kind: 'model', at, text: reply },
    ] },
  })
  const render = (entry: AgentEntry) => root.render(<HostProvider value={hostContext}><V1Boundary style={{ width: 750, height: 650, display: 'flex' }}><AgentDetail agent={entry} visible loadDetail={load} onBack={() => {}} onOpenThread={() => {}} /></V1Boundary></HostProvider>)
  const live = () => /Thinking|Working for/u.test(el.querySelector('[data-goat2-timeline-root]')?.textContent ?? '')
  try {
    flushSync(() => render(running))
    await expect.element(page.getByText(reply)).toBeVisible()
    await vi.waitFor(() => expect(live()).toBe(true))
    flushSync(() => render({ ...running, lifecycle: 'done' }))
    await vi.waitFor(() => expect(live()).toBe(false))
    await expect.element(page.getByText(reply)).toBeVisible()
  } finally { root.unmount(); el.remove() }
})
