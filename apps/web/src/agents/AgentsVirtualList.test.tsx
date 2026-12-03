// @vitest-environment jsdom
import { act, createElement } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { setWebLocaleForTest } from '../i18n/index.ts'
import type { AgentEntry, AgentProjection } from './model.ts'
import {
  AGENT_GROUP_LABELS,
  AGENT_SEARCH_THRESHOLD,
  AgentsVirtualList,
  agentListGroup,
  matchesAgentQuery,
  orderAgentsForList,
} from './AgentsVirtualList.tsx'
import { AgentDetail, type AgentDetailData, type LoadAgentDetail } from './AgentDetail.tsx'
import { AgentsSurface } from './AgentsSurface.tsx'

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true

vi.mock('@legendapp/list/react', () => ({
  LegendList: ({
    data,
    keyExtractor,
    renderItem,
  }: {
    data: readonly AgentEntry[]
    keyExtractor: (item: AgentEntry, index: number) => string
    renderItem: (info: { item: AgentEntry; index: number }) => unknown
  }) =>
    createElement(
      'div',
      { 'data-testid': 'mock-legend-list' },
      data.map((item, index) =>
        createElement('div', { key: keyExtractor(item, index) }, renderItem({ item, index }) as never),
      ),
    ),
}))

vi.mock('./AgentTranscript', () => ({
  AgentTranscript: ({ data }: { data: Extract<AgentDetailData, { kind: 'available' }> }) =>
    createElement('div', { 'data-testid': 'mock-transcript' }, data.activity ?? data.finalResponse ?? ''),
}))

vi.mock('./AgentListRow', () => ({
  AgentRowStatus: ({ agent, action }: { agent: AgentEntry; action?: unknown }) =>
    createElement('span', { 'data-testid': `status-${agent.key}` }, agent.lifecycle, action as never),
}))

vi.mock('./AgentAvatar', () => ({
  AgentAvatar: () => createElement('span', { 'data-testid': 'mock-avatar' }),
}))

vi.mock('@v1/surfaces', async () => {
  const React = await import('react')
  return {
    V1ProviderSubagentRow: () => createElement('div', { 'data-testid': 'mock-provider-row' }),
    V1Boundary: ({ children }: { children?: unknown }) => createElement('div', null, children as never),
    V1ThreadComposer: ({ input, picker, send, statusStrip, showAttach = true }: {
      input?: unknown
      picker?: unknown
      send?: unknown
      statusStrip?: unknown
      showAttach?: boolean
    }) =>
      createElement(
        'div',
        { 'data-goat2-composer': '', 'data-show-attach': String(showAttach) },
        statusStrip as never,
        input as never,
        picker as never,
        send as never,
      ),
    V1ComposerEditor: React.forwardRef(function MockComposerEditor(
      { value, placeholder, ariaLabel, disabled, onChange, onSubmit }: {
        value: string
        placeholder: string
        ariaLabel?: string
        disabled?: boolean
        onChange: (next: string) => void
        onSubmit: () => void
      },
      ref,
    ) {
      const latestRef = React.useRef(value)
      latestRef.current = value
      React.useImperativeHandle(ref, () => ({
        focus: () => {},
        focusAtEnd: () => {},
        insertText: () => {},
        insertTextAtCursor: () => {},
        insertChips: () => {},
        getValue: () => latestRef.current,
        getContextRecords: () => [],
        setValue: (next: string) => {
          latestRef.current = next
          onChange(next)
        },
        isCaretAtVisualEdge: () => false,
        replaceTriggerWithChip: () => {},
        replaceTriggerWithText: () => {},
        clearTrigger: () => {},
      }))
      return createElement('textarea', {
        'data-goat2-composer-editor': 'true',
        'aria-label': ariaLabel,
        placeholder,
        disabled,
        value,
        onChange: (event: { target: { value: string } }) => onChange(event.target.value),
        onKeyDown: (event: import('react').KeyboardEvent<HTMLTextAreaElement>) => {
          const native = event.nativeEvent as KeyboardEvent
          if (event.repeat || event.key !== 'Enter' || event.shiftKey || event.altKey || event.ctrlKey || event.metaKey || native.isComposing || native.keyCode === 229) return
          event.preventDefault()
          onSubmit()
        },
      })
    }),
  }
})

let cleanup: (() => void) | null = null

afterEach(() => {
  cleanup?.()
  cleanup = null
  setWebLocaleForTest(null)
  document.body.innerHTML = ''
})

function makeAgent(key: string, overrides: Partial<AgentEntry> = {}): AgentEntry {
  return {
    key,
    origin: 'app_owned',
    parentThreadId: 'parent-1',
    childThreadId: `child-${key}`,
    itemId: null,
    runId: `run-${key}`,
    driver: null,
    subagentId: null,
    title: `Agent ${key}`,
    task: `Task for ${key}`,
    providerInstanceId: 'codex',
    model: 'gpt-5',
    effort: null,
    lifecycle: 'running',
    needsYou: false,
    createdAt: 1000,
    updatedAt: 2000,
    summary: null,
    canOpen: true,
    canStop: true,
    canOpenDetail: true,
    ...overrides,
  }
}

function makeProjection(entries: readonly AgentEntry[]): AgentProjection {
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

function mount(element: ReturnType<typeof createElement>): HTMLDivElement {
  const container = document.createElement('div')
  document.body.appendChild(container)
  const root = createRoot(container)
  act(() => {
    root.render(element)
  })
  cleanup = () => {
    act(() => root.unmount())
    container.remove()
  }
  return container
}

function setInputValue(input: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const prototype =
    input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype
  const setter = Object.getOwnPropertyDescriptor(prototype, 'value')?.set
  setter?.call(input, value)
  input.dispatchEvent(new Event('input', { bubbles: true }))
}

describe('AgentsVirtualList grouping, O(1) indexing, and search bar', () => {
  it('groups agents deterministically in priority order and never lumps failed, stopped, waiting, or unknown under Completed', () => {
    const entries = [
      makeAgent('unknown-1', { lifecycle: 'unknown', title: 'Unknown worker' }),
      makeAgent('done-1', { lifecycle: 'done', title: 'Done worker' }),
      makeAgent('stopped-1', { lifecycle: 'interrupted', title: 'Stopped worker' }),
      makeAgent('failed-1', { lifecycle: 'failed', title: 'Failed worker' }),
      makeAgent('queued-1', { lifecycle: 'queued', title: 'Queued worker' }),
      makeAgent('running-1', { lifecycle: 'running', title: 'Running worker' }),
      makeAgent('wait-done', { lifecycle: 'done', needsYou: true, title: 'Waiting worker' }),
      makeAgent('wait-run', { lifecycle: 'running', needsYou: true, title: 'Needs input worker' }),
    ]

    expect(entries.map(agentListGroup)).toEqual([
      'other',
      'completed',
      'stopped',
      'failed',
      'working',
      'working',
      'attention',
      'attention',
    ])

    const ordered = orderAgentsForList(entries)
    expect(ordered.map(entry => entry.key)).toEqual([
      'wait-done',
      'wait-run',
      'failed-1',
      'queued-1',
      'running-1',
      'stopped-1',
      'done-1',
      'unknown-1',
    ])

    const container = mount(
      createElement(AgentsVirtualList, {
        entries,
        providers: [],
        bot: null,
        activeKey: null,
        results: new Map(),
        pending: new Set<string>(),
        stopEnabled: true,
        onDetail: vi.fn(),
        onOpenThread: vi.fn(),
        onStop: vi.fn(),
      }),
    )

    const headings = [...container.querySelectorAll('[data-agent-group-heading]')].map(node => ({
      group: node.getAttribute('data-agent-group-heading'),
      text: node.textContent?.trim(),
    }))
    expect(headings).toEqual([
      { group: 'attention', text: AGENT_GROUP_LABELS.attention },
      { group: 'failed', text: AGENT_GROUP_LABELS.failed },
      { group: 'working', text: AGENT_GROUP_LABELS.working },
      { group: 'stopped', text: AGENT_GROUP_LABELS.stopped },
      { group: 'completed', text: AGENT_GROUP_LABELS.completed },
      { group: 'other', text: AGENT_GROUP_LABELS.other },
    ])

    // Stop action uses crisp inline SVG (aria-hidden) instead of raw square glyph.
    const stopBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Stop Running worker"]')
    expect(stopBtn).not.toBeNull()
    expect(stopBtn?.querySelector('svg[aria-hidden="true"]')).not.toBeNull()
    expect(stopBtn?.textContent).not.toContain('■')

    // Localizes group headings and labels cleanly in Korean.
    act(() => setWebLocaleForTest('ko'))
    expect(container.textContent).toContain('확인 필요')
    expect(container.textContent).toContain('실패')
    expect(container.textContent).toContain('작업 중')
    expect(container.textContent).toContain('완료')
    act(() => setWebLocaleForTest('en'))

    const rows = [...container.querySelectorAll('[data-agent-row]')].map(node =>
      node.getAttribute('data-agent-row'),
    )
    expect(rows).toEqual(ordered.map(entry => entry.key))
  })

  it('does not render Completed heading when only failed, stopped, waiting, and unknown agents exist', () => {
    const entries = [
      makeAgent('f1', { lifecycle: 'failed' }),
      makeAgent('s1', { lifecycle: 'interrupted' }),
      makeAgent('w1', { lifecycle: 'unknown', needsYou: true }),
      makeAgent('u1', { lifecycle: 'unknown' }),
    ]
    const container = mount(
      createElement(AgentsVirtualList, {
        entries,
        providers: [],
        bot: null,
        activeKey: null,
        results: new Map(),
        pending: new Set<string>(),
        stopEnabled: false,
        onDetail: vi.fn(),
        onOpenThread: vi.fn(),
        onStop: vi.fn(),
      }),
    )
    const headingTexts = [...container.querySelectorAll('[data-agent-group-heading]')].map(
      node => node.textContent?.trim(),
    )
    expect(headingTexts).toEqual(['Needs attention', 'Failed', 'Stopped', 'Status unavailable'])
    expect(headingTexts).not.toContain('Completed')
  })

  it('hides the search bar when entries.length <= 6 and shows it when entries.length > 6', () => {
    const sixEntries = Array.from({ length: AGENT_SEARCH_THRESHOLD }, (_, i) =>
      makeAgent(`a-${i}`, { title: `Worker ${i}` }),
    )
    const containerSix = mount(
      createElement(AgentsVirtualList, {
        entries: sixEntries,
        providers: [],
        bot: null,
        activeKey: null,
        results: new Map(),
        pending: new Set<string>(),
        stopEnabled: false,
        onDetail: vi.fn(),
        onOpenThread: vi.fn(),
        onStop: vi.fn(),
      }),
    )
    expect(containerSix.querySelector('input[aria-label="Filter agents"]')).toBeNull()
    cleanup?.()
    cleanup = null

    const sevenEntries = [
      makeAgent('a-0', { title: 'Alpha', task: 'Audit database', model: 'claude-sonnet', lifecycle: 'running' }),
      makeAgent('a-1', { title: 'Beta', task: 'Lint stylesheets', model: 'gpt-5', lifecycle: 'failed' }),
      makeAgent('a-2', { title: 'Gamma', task: 'Check migrations', model: 'o4-mini', lifecycle: 'interrupted' }),
      makeAgent('a-3', { title: 'Delta', task: 'Run tests', model: 'gpt-5', lifecycle: 'done' }),
      makeAgent('a-4', { title: 'Epsilon', task: 'Wait approval', model: 'claude-opus', lifecycle: 'running', needsYou: true }),
      makeAgent('a-5', { title: 'Zeta', task: 'Build bundle', model: 'gpt-5', lifecycle: 'running' }),
      makeAgent('a-6', { title: 'Eta', task: 'Inspect logs', model: 'gpt-5', lifecycle: 'done' }),
    ]

    const containerSeven = mount(
      createElement(AgentsVirtualList, {
        entries: sevenEntries,
        providers: [],
        bot: null,
        activeKey: null,
        results: new Map(),
        pending: new Set<string>(),
        stopEnabled: false,
        onDetail: vi.fn(),
        onOpenThread: vi.fn(),
        onStop: vi.fn(),
      }),
    )

    const input = containerSeven.querySelector<HTMLInputElement>('input[aria-label="Filter agents"]')
    expect(input).not.toBeNull()

    // Filter by display name
    act(() => setInputValue(input!, 'alpha'))
    expect([...containerSeven.querySelectorAll('[data-agent-row]')].map(n => n.getAttribute('data-agent-row'))).toEqual(['a-0'])
    expect(containerSeven.querySelector('[data-agent-filter-count]')?.textContent).toBe('1 / 7')

    // Filter by task
    act(() => setInputValue(input!, 'migrations'))
    expect([...containerSeven.querySelectorAll('[data-agent-row]')].map(n => n.getAttribute('data-agent-row'))).toEqual(['a-2'])

    // Filter by model
    act(() => setInputValue(input!, 'claude-opus'))
    expect([...containerSeven.querySelectorAll('[data-agent-row]')].map(n => n.getAttribute('data-agent-row'))).toEqual(['a-4'])

    // Filter by status/lifecycle
    act(() => setInputValue(input!, 'failed'))
    expect([...containerSeven.querySelectorAll('[data-agent-row]')].map(n => n.getAttribute('data-agent-row'))).toEqual(['a-1'])

    act(() => setInputValue(input!, 'waiting'))
    expect([...containerSeven.querySelectorAll('[data-agent-row]')].map(n => n.getAttribute('data-agent-row'))).toEqual(['a-4'])

    act(() => setInputValue(input!, 'stopped'))
    expect([...containerSeven.querySelectorAll('[data-agent-row]')].map(n => n.getAttribute('data-agent-row'))).toEqual(['a-2'])

    // Empty filter state + Clear filter button
    act(() => setInputValue(input!, 'no-such-agent'))
    expect(containerSeven.querySelectorAll('[data-agent-row]')).toHaveLength(0)
    expect(containerSeven.textContent).toContain('No agents match')
    const clearEmptyBtn = [...containerSeven.querySelectorAll('button')].find(
      btn => btn.textContent?.trim() === 'Clear filter',
    )
    expect(clearEmptyBtn).toBeDefined()
    act(() => {
      clearEmptyBtn?.click()
    })
    expect(input?.value).toBe('')
    expect(containerSeven.querySelectorAll('[data-agent-row]')).toHaveLength(7)

    // Clear button inside input bar
    act(() => setInputValue(input!, 'Beta'))
    expect(containerSeven.querySelectorAll('[data-agent-row]')).toHaveLength(1)
    const inlineClear = containerSeven.querySelector<HTMLButtonElement>('button[aria-label="Clear filter"]')
    expect(inlineClear).not.toBeNull()
    act(() => {
      inlineClear?.click()
    })
    expect(containerSeven.querySelectorAll('[data-agent-row]')).toHaveLength(7)
  })

  it('matchesAgentQuery covers display name, task, model, and status fields', () => {
    const entry = makeAgent('x', { title: null, task: 'Verify schema', model: 'gemini-pro', lifecycle: 'failed' })
    expect(matchesAgentQuery(entry, 0, 'verify')).toBe(true)
    expect(matchesAgentQuery(entry, 0, 'gemini')).toBe(true)
    expect(matchesAgentQuery(entry, 0, 'failed')).toBe(true)
    expect(matchesAgentQuery(entry, 0, 'completed')).toBe(false)
  })
})

describe('AgentDetail stepper and Enter-to-send', () => {
  it('wires prev/next stepper in AgentsSurface along the ordered list and disables at boundaries', async () => {
    const entries = [
      makeAgent('done-1', { lifecycle: 'done', title: 'Finished third' }),
      makeAgent('run-1', { lifecycle: 'running', title: 'Working second' }),
      makeAgent('wait-1', { lifecycle: 'running', needsYou: true, title: 'Attention first' }),
    ]
    const loadDetail = vi.fn<LoadAgentDetail>(async agent => ({
      kind: 'available',
      activity: `Activity for ${agent.title}`,
      finalResponse: null,
    }))

    const container = mount(
      createElement(AgentsSurface, {
        projection: makeProjection(entries),
        providers: [],
        visible: true,
        onOpenThread: vi.fn(),
        loadDetail,
        selectedAgentKey: 'wait-1',
      }),
    )

    await vi.waitFor(() => {
      expect(container.querySelector('[aria-label="Agent detail"] h2')?.textContent).toBe('Attention first')
    })

    const prevBtn = () => container.querySelector<HTMLButtonElement>('button[aria-label="Previous agent"]')
    const nextBtn = () => container.querySelector<HTMLButtonElement>('button[aria-label="Next agent"]')
    const pos = () => container.querySelector('[data-agent-stepper-position]')?.textContent?.trim()

    expect(pos()).toBe('1 / 3')
    expect(prevBtn()?.disabled).toBe(true)
    expect(nextBtn()?.disabled).toBe(false)
    expect(prevBtn()?.querySelector('svg[aria-hidden="true"]')).not.toBeNull()
    expect(nextBtn()?.querySelector('svg[aria-hidden="true"]')).not.toBeNull()
    expect(prevBtn()?.textContent).not.toContain('‹')
    expect(nextBtn()?.textContent).not.toContain('›')

    // Step forward -> Working second
    act(() => {
      nextBtn()?.click()
    })
    await vi.waitFor(() => {
      expect(container.querySelector('[aria-label="Agent detail"] h2')?.textContent).toBe('Working second')
    })
    expect(pos()).toBe('2 / 3')
    expect(prevBtn()?.disabled).toBe(false)
    expect(nextBtn()?.disabled).toBe(false)

    // Step forward -> Finished third
    act(() => {
      nextBtn()?.click()
    })
    await vi.waitFor(() => {
      expect(container.querySelector('[aria-label="Agent detail"] h2')?.textContent).toBe('Finished third')
    })
    expect(pos()).toBe('3 / 3')
    expect(prevBtn()?.disabled).toBe(false)
    expect(nextBtn()?.disabled).toBe(true)

    // Step back -> Working second
    act(() => {
      prevBtn()?.click()
    })
    await vi.waitFor(() => {
      expect(container.querySelector('[aria-label="Agent detail"] h2')?.textContent).toBe('Working second')
    })
    expect(pos()).toBe('2 / 3')
  })

  it('hides the stepper when there is only one agent', async () => {
    const entries = [makeAgent('solo', { title: 'Only agent' })]
    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({
      kind: 'available',
      activity: 'Working',
      finalResponse: null,
    }))

    const container = mount(
      createElement(AgentsSurface, {
        projection: makeProjection(entries),
        providers: [],
        visible: true,
        onOpenThread: vi.fn(),
        loadDetail,
        selectedAgentKey: 'solo',
      }),
    )

    await vi.waitFor(() => {
      expect(container.querySelector('[aria-label="Agent detail"] h2')?.textContent).toBe('Only agent')
    })
    expect(container.querySelector('button[aria-label="Previous agent"]')).toBeNull()
    expect(container.querySelector('button[aria-label="Next agent"]')).toBeNull()
  })

  it('submits on Enter, preserves newline on Shift+Enter, and ignores Enter during IME composition', async () => {
    const sendMessage = vi.fn(async () => {})
    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({
      kind: 'available',
      activity: 'Ready',
      finalResponse: null,
    }))
    const agent = makeAgent('chat-1', { title: 'Chatty', childThreadId: 'child-chat-1' })

    const container = mount(
      createElement(AgentDetail, {
        agent,
        visible: true,
        loadDetail,
        onBack: vi.fn(),
        onOpenThread: vi.fn(),
        sendMessage,
      }),
    )

    const textarea = container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message Chatty"]')
    expect(textarea).not.toBeNull()

    // Shift+Enter does NOT submit and does NOT preventDefault
    act(() => setInputValue(textarea!, 'Line 1'))
    const shiftEnter = new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true, cancelable: true })
    act(() => {
      textarea!.dispatchEvent(shiftEnter)
    })
    expect(shiftEnter.defaultPrevented).toBe(false)
    expect(sendMessage).not.toHaveBeenCalled()

    // IME composition (isComposing: true) does NOT submit
    const imeComposing = new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true })
    act(() => {
      textarea!.dispatchEvent(imeComposing)
    })
    expect(imeComposing.defaultPrevented).toBe(false)
    expect(sendMessage).not.toHaveBeenCalled()

    // macOS CJK IME VK_PROCESSKEY (keyCode === 229, isComposing === false) does NOT submit
    const ime229 = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    Object.defineProperty(ime229, 'keyCode', { value: 229 })
    act(() => {
      textarea!.dispatchEvent(ime229)
    })
    expect(ime229.defaultPrevented).toBe(false)
    expect(sendMessage).not.toHaveBeenCalled()

    // Plain Enter submits and clears draft
    const plainEnter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    await act(async () => {
      textarea!.dispatchEvent(plainEnter)
      await Promise.resolve()
    })
    expect(plainEnter.defaultPrevented).toBe(true)
    expect(sendMessage).toHaveBeenCalledTimes(1)
    expect(sendMessage).toHaveBeenCalledWith('child-chat-1', 'Line 1')
    expect(textarea!.value).toBe('')
  })

  it('ignores repeated Enter and blocks duplicate submits while a send is in flight', async () => {
    let resolveSend!: () => void
    const sendMessage = vi.fn(
      () => new Promise<void>(resolve => { resolveSend = resolve }),
    )
    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({
      kind: 'available',
      activity: 'Ready',
      finalResponse: null,
    }))
    const agent = makeAgent('chat-2', { title: 'Steady', childThreadId: 'child-chat-2' })

    const container = mount(
      createElement(AgentDetail, {
        agent,
        visible: true,
        loadDetail,
        onBack: vi.fn(),
        onOpenThread: vi.fn(),
        sendMessage,
      }),
    )

    const textarea = container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message Steady"]')!
    act(() => setInputValue(textarea, 'Once only'))

    // Key auto-repeat Enter must be ignored completely
    const repeatEnter = new KeyboardEvent('keydown', { key: 'Enter', repeat: true, bubbles: true, cancelable: true })
    act(() => {
      textarea.dispatchEvent(repeatEnter)
    })
    expect(sendMessage).not.toHaveBeenCalled()

    // Two rapid Enter presses while sendMessage is still pending only send once
    act(() => {
      textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
      textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    })
    expect(sendMessage).toHaveBeenCalledTimes(1)
    expect(container.querySelector<HTMLButtonElement>('button[data-send]')?.disabled).toBe(true)

    await act(async () => {
      resolveSend()
      await Promise.resolve()
    })
    expect(textarea.value).toBe('')
  })
})
