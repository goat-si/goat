import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { HostProvider, loadHostFromLocation } from '../../../../host/HostProvider'
import { item, line } from '../../../../host/fakeHost'
import { AgentsSurface } from '../../../../agents/AgentsSurface'
import type { AgentDetailData } from '../../../../agents/AgentDetail'
import type { AgentEntry, AgentProjection } from '../../../../agents/model'
import { V1Boundary } from '../../V1Boundary'

const hostContext = await loadHostFromLocation()
const at = '2026-12-03T08:15:00.000Z'

function makeEntries(): AgentEntry[] {
  const now = Date.now()
  return [
    {
      key: 'merge-u1',
      origin: 'app_owned',
      parentThreadId: 'parent',
      childThreadId: 'child-merge-u1',
      itemId: null,
      runId: 'run-u1',
      driver: 'codex',
      subagentId: null,
      title: 'merge: goat2_mobile_fs_scope Unit 1 → goat2',
      task: '코디네이터 — 이어서 방금 보고 고마워.',
      providerInstanceId: null,
      model: 'gpt-6.2-sol',
      effort: 'High',
      lifecycle: 'running',
      needsYou: false,
      createdAt: now - 516_000,
      updatedAt: now,
      summary: null,
      canOpen: true,
      canStop: true,
      canOpenDetail: true,
    },
    {
      key: 'merge-u2',
      origin: 'app_owned',
      parentThreadId: 'parent',
      childThreadId: 'child-merge-u2',
      itemId: null,
      runId: 'run-u2',
      driver: 'codex',
      subagentId: null,
      title: 'merge: goat2_mobile_ux Unit 2 → goat2',
      task: 'Run diff-scoped verification gate and land cleanly.',
      providerInstanceId: null,
      model: 'gpt-6.2-sol',
      effort: null,
      lifecycle: 'running',
      needsYou: false,
      createdAt: now - 121_000,
      updatedAt: now,
      summary: null,
      canOpen: true,
      canStop: true,
      canOpenDetail: true,
    },
    {
      key: 'native-done',
      origin: 'provider_native',
      parentThreadId: 'parent',
      childThreadId: null,
      itemId: 'item-native-1',
      runId: 'run-n1',
      driver: 'codex',
      subagentId: 'sub-n1',
      title: 'Lovelace: audit right panel layout',
      task: 'Compare Side tab and Agents tab layout rules.',
      providerInstanceId: null,
      model: 'gpt-6.2',
      effort: null,
      lifecycle: 'done',
      needsYou: false,
      createdAt: now - 672_000,
      updatedAt: now - 30_000,
      summary: null,
      canOpen: false,
      canStop: false,
      canOpenDetail: true,
    },
  ]
}

function makeProjection(entries: AgentEntry[]): AgentProjection {
  return {
    entries,
    counts: {
      total: entries.length,
      running: entries.filter(e => e.lifecycle === 'running').length,
      needsYou: entries.filter(e => e.needsYou).length,
      failed: entries.filter(e => e.lifecycle === 'failed').length,
      done: entries.filter(e => e.lifecycle === 'done').length,
    },
    loading: false,
    stale: false,
    complete: true,
    nativeAgentsTruncated: false,
    nativeAgentsDropped: 0,
    sourceRevision: 1,
  }
}

const sampleLines = [
  line(1, at, { type: 'input.accepted', inputId: 'in-1', from: { kind: 'user' }, mode: 'followup', text: 'Check the test gate and report status.', clientRequestId: 'in-1' }),
  line(2, at, { type: 'run.started', runId: 'run-u1', inputIds: ['in-1'], generation: 1, engineRef: null }),
  line(3, at, { type: 'item.completed', runId: 'run-u1', engineLocator: null, item: item('child-merge-u1', 'run-u1', 'msg-1', at, { type: 'assistant_message', messageId: 'msg-1', text: 'TypeScript checks passed and the build is green.', streaming: false }) }),
  line(4, at, { type: 'run.finished', runId: 'run-u1', outcome: 'completed' }),
]

const frame = () => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))

it('renders a single-column Agents panel without duplicate headings, uses the standard composer in detail, navigates list<->detail, and sends messages to the subagent', async () => {
  await page.viewport(1200, 800)
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  const entries = makeEntries()
  const sendMessage = vi.fn(async () => {})
  const onOpenAgent = vi.fn()
  const loadDetail = vi.fn(async (agent: AgentEntry): Promise<AgentDetailData> =>
    agent.origin === 'app_owned'
      ? { kind: 'available', activity: null, finalResponse: null, thread: { lines: sampleLines, streaming: {}, running: {}, streamKinds: {} } }
      : { kind: 'available', activity: null, task: agent.task, finalResponse: 'Audit finished cleanly.' },
  )

  try {
    flushSync(() =>
      root.render(
        <HostProvider value={hostContext}>
          <V1Boundary style={{ width: 760, height: 680, display: 'flex', flexDirection: 'column' }}>
            <AgentsSurface
              projection={makeProjection(entries)}
              providers={[]}
              visible
              onOpenThread={() => {}}
              onOpenAgent={onOpenAgent}
              sendMessage={sendMessage}
              loadDetail={loadDetail}
              stopAgents={async () => []}
            />
          </V1Boundary>
        </HostProvider>,
      ),
    )
    await frame()

    // 1. No redundant "Agents N" heading inside the panel (the right-panel tab already shows it).
    expect(host.querySelector('h1')).toBeNull()
    expect(host.textContent).not.toMatch(/\bAgents\s+3\b/)

    // 2. List rows have readable full width without a cramped second column.
    expect(host.querySelector('aside')).toBeNull()
    const firstRow = host.querySelector<HTMLElement>('[data-agent-row="merge-u1"]')!
    expect(firstRow.getBoundingClientRect().width).toBeGreaterThan(600)
    expect(firstRow.textContent).toContain('Working')

    // 3. Clicking a row enters single-column detail with no second <aside> column even at 760px width.
    await userEvent.click(page.getByRole('button', { name: 'Details for merge: goat2_mobile_fs_scope Unit 1 → goat2' }))
    await expect.element(page.getByText('TypeScript checks passed and the build is green.')).toBeVisible()
    expect(host.querySelector('aside')).toBeNull()
    expect(host.textContent).not.toContain('All agents (3)')
    expect(host.textContent).not.toContain('Agents (3)')

    // Full View displays its label alongside the icon and retains its accessible name.
    const fullViewButton = host.querySelector<HTMLButtonElement>('button[aria-label="Full View"]')
    expect(fullViewButton).not.toBeNull()
    expect(fullViewButton?.textContent?.trim()).toBe('Full View')
    expect(fullViewButton?.querySelector('svg')).not.toBeNull()

    // 4. Standard V1ThreadComposer + V1ComposerEditor is mounted (no hand-rolled textarea), hiding inapplicable controls.
    expect(host.querySelector('textarea')).toBeNull()
    expect(host.querySelector('[data-goat2-composer]')).not.toBeNull()
    expect(host.querySelector('[data-chat-composer-surface="true"]')).not.toBeNull()
    expect(host.querySelector('[data-composer-attach="true"]')).toBeNull()
    expect(host.querySelector('[data-resting-block="mode"]')).toBeNull()
    expect(host.querySelector('[data-goat2-timeline-root]')).not.toBeNull()

    // 5. Typing into the standard composer and clicking Send delivers the message to the subagent child thread.
    const editor = host.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]')!
    expect(editor).not.toBeNull()
    await userEvent.click(editor)
    await userEvent.type(editor, 'Please verify the lint step too')
    const sendButton = host.querySelector<HTMLButtonElement>('[data-goat2-composer] button[data-send]')!
    expect(sendButton).not.toBeNull()
    await userEvent.click(sendButton)
    await expect.poll(() => sendMessage.mock.calls.length).toBe(1)
    expect(sendMessage).toHaveBeenCalledWith('child-merge-u1', 'Please verify the lint step too')

    // 6. Stepper moves to a finished native agent: GOAT 1's ProviderSubagentBar takes the composer's place (v1
    //    ChatView.tsx:1821-1823, 3680-3700 @ 916b5ccc1b2), no disabled composer (goat2_ts_agents_panel_render).
    await userEvent.click(page.getByRole('button', { name: 'Next agent' }))
    await userEvent.click(page.getByRole('button', { name: 'Next agent' }))
    await expect.element(page.getByText('Audit finished cleanly.')).toBeVisible()
    await expect.poll(() => host.querySelector('[data-agent-provider-bar]')?.textContent ?? '').toContain('Runs on its own')
    expect(host.querySelector('[data-agent-provider-bar]')?.textContent).toContain('Completed in')
    expect(host.querySelector('[data-goat2-composer]')).toBeNull()

    // 7. Back button returns to the full-width list view.
    await userEvent.click(page.getByRole('button', { name: 'Back' }))
    expect(host.querySelector('[aria-label="Agent detail"]')).toBeNull()
    expect(host.querySelector('[data-agent-row="merge-u1"]')).not.toBeNull()
  } finally {
    root.unmount()
    host.remove()
  }
})
