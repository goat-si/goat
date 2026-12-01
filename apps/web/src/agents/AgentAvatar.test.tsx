// @vitest-environment jsdom
import { act, createElement } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, describe, expect, it } from 'vitest'
import type { BotProfile, ProviderCapabilities, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentAvatar, NeedsYouDot } from './AgentAvatar'
import type { AgentEntry } from './model'

;(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true

if (typeof window.matchMedia !== 'function') {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  })
}

const EMPTY_CAPS = {} as ProviderCapabilities
const cleanups: Array<() => void> = []

afterEach(() => {
  while (cleanups.length > 0) {
    cleanups.pop()?.()
  }
})

function render(node: ReturnType<typeof createElement>): HTMLDivElement {
  const host = document.createElement('div')
  document.body.appendChild(host)
  const root = createRoot(host)
  act(() => {
    root.render(node)
  })
  cleanups.push(() => {
    act(() => {
      root.unmount()
    })
    host.remove()
  })
  return host
}

const makeAgent = (patch: Partial<AgentEntry> = {}): AgentEntry => ({
  key: 'thread:child-1',
  origin: 'app_owned',
  parentThreadId: 'parent-1',
  childThreadId: 'child-1',
  itemId: null,
  runId: 'run-1',
  driver: null,
  subagentId: null,
  title: 'Worker',
  task: 'Inspect changes',
  providerInstanceId: 'codex',
  model: 'gpt-5',
  effort: null,
  lifecycle: 'done',
  needsYou: false,
  createdAt: 1,
  updatedAt: 2,
  summary: null,
  canOpen: true,
  canStop: false,
  canOpenDetail: true,
  ...patch,
})

const makeProvider = (
  instanceId: string,
  driver: string,
  overrides: Partial<ServerProviderEntry> = {},
): ServerProviderEntry => ({
  instanceId,
  driver,
  enabled: true,
  capabilities: EMPTY_CAPS,
  probe: {
    installed: true,
    version: '1.0.0',
    status: 'ready',
    auth: { status: 'authenticated', label: `${driver} Pro`, email: `${driver}@example.com` },
    models: [],
    checkedAt: '2026-12-01T00:00:00.000Z',
  },
  ...overrides,
})

const mainBot: BotProfile = {
  botId: 'bot-main',
  name: 'GOAT',
  purpose: 'Main assistant',
  role: 'main',
  face: { shape: 'squircle', color: 'slate', goat: true },
  sessionThreadId: 'parent-1',
  defaultModelSelection: { instanceId: 'codex', model: 'gpt-5' },
}

describe('AgentAvatar', () => {
  it('renders a real provider icon for app_owned child threads when provider is supplied (including custom instanceId)', () => {
    const provider = makeProvider('claude-work', 'claudeAgent', { displayName: 'Claude Work' })
    const host = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ origin: 'app_owned', providerInstanceId: 'claude-work', driver: null }),
        provider,
      }),
    )
    expect(host.querySelector('[data-agent-avatar="idle"]')).not.toBeNull()
    expect(host.querySelector('[role="img"][aria-label="Claude Work"] svg')).not.toBeNull()
    expect(host.querySelector('[data-bot-face]')).toBeNull()
    expect(host.querySelector('[data-provider-fallback]')).toBeNull()
  })

  it('renders a real provider glyph for app_owned child threads from agent.driver when provider is null', () => {
    const host = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ origin: 'app_owned', providerInstanceId: null, driver: 'claudeAgent' }),
        provider: null,
      }),
    )
    expect(host.querySelector('[data-agent-avatar="idle"]')).not.toBeNull()
    expect(host.querySelector('[data-provider-fallback="claudeAgent"] svg')).not.toBeNull()
    expect(host.querySelector('[data-bot-face]')).toBeNull()
  })

  it('renders a real provider icon for provider_native subagents', () => {
    const provider = makeProvider('codex', 'codex', { displayName: 'Codex' })
    const withProvider = render(
      createElement(AgentAvatar, {
        agent: makeAgent({
          key: 'native:parent-1:codex:sub-1',
          origin: 'provider_native',
          childThreadId: null,
          driver: 'codex',
          subagentId: 'sub-1',
          providerInstanceId: 'codex',
        }),
        provider,
      }),
    )
    expect(withProvider.querySelector('[data-agent-avatar="idle"]')).not.toBeNull()
    expect(withProvider.querySelector('[role="img"][aria-label="Codex"] svg')).not.toBeNull()
    expect(withProvider.querySelector('[data-bot-face]')).toBeNull()

    const withoutProvider = render(
      createElement(AgentAvatar, {
        agent: makeAgent({
          key: 'native:parent-1:antigravity:sub-2',
          origin: 'provider_native',
          childThreadId: null,
          driver: 'antigravity',
          subagentId: 'sub-2',
          providerInstanceId: null,
        }),
        provider: null,
        bot: mainBot,
      }),
    )
    expect(withoutProvider.querySelector('[data-provider-fallback="antigravity"] svg')).not.toBeNull()
    expect(withoutProvider.querySelector('[data-bot-face]')).toBeNull()
  })

  it('keeps V1BotFaceAt only for a main bot thread with no providerInstanceId, provider, or driver', () => {
    const host = render(
      createElement(AgentAvatar, {
        agent: makeAgent({
          origin: 'app_owned',
          providerInstanceId: null,
          driver: null,
          lifecycle: 'running',
        }),
        provider: null,
        bot: mainBot,
      }),
    )
    expect(host.querySelector('[data-bot-face="working"] svg')).not.toBeNull()
    expect(host.querySelector('[data-agent-avatar]')).toBeNull()
    expect(host.querySelector('[data-provider-fallback]')).toBeNull()
  })

  it('renders V1AgentProviderIcon instead of bot face for a main bot child thread that has a providerInstanceId', () => {
    const host = render(
      createElement(AgentAvatar, {
        agent: makeAgent({
          origin: 'app_owned',
          providerInstanceId: 'codex',
          driver: null,
          lifecycle: 'done',
        }),
        provider: null,
        bot: mainBot,
      }),
    )
    expect(host.querySelector('[data-agent-avatar="idle"]')).not.toBeNull()
    expect(host.querySelector('[data-provider-fallback="codex"] svg')).not.toBeNull()
    expect(host.querySelector('[data-bot-face]')).toBeNull()
  })

  it('renders working, waiting, failed, and idle status indicators on the provider-icon avatar', () => {
    const working = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ lifecycle: 'running', needsYou: false }),
      }),
    )
    expect(working.querySelector('[data-agent-avatar="working"]')).not.toBeNull()
    const workingDot = working.querySelector('[data-agent-avatar-status="working"]')
    expect(workingDot).not.toBeNull()
    expect(workingDot?.className).toContain('bg-foreground/60')
    expect(workingDot?.className).not.toContain('bg-sky-500')

    const queued = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ lifecycle: 'queued', needsYou: false }),
      }),
    )
    expect(queued.querySelector('[data-agent-avatar="working"]')).not.toBeNull()
    expect(queued.querySelector('[data-agent-avatar-status="working"]')).not.toBeNull()

    const waiting = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ lifecycle: 'running', needsYou: true }),
      }),
    )
    expect(waiting.querySelector('[data-agent-avatar="waiting"]')).not.toBeNull()
    const waitingDot = waiting.querySelector<HTMLElement>('[data-agent-avatar-status="waiting"]')
    expect(waitingDot).not.toBeNull()
    expect(waitingDot?.style.backgroundColor).toContain('var(--goat2-accent-blue, #0169CC)')

    const failed = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ lifecycle: 'failed', needsYou: false }),
      }),
    )
    expect(failed.querySelector('[data-agent-avatar="failed"]')).not.toBeNull()
    const failedDot = failed.querySelector('[data-agent-avatar-status="failed"]')
    expect(failedDot).not.toBeNull()
    expect(failedDot?.className).toContain('bg-destructive')
    expect(failedDot?.className).not.toContain('bg-red-600')

    const idle = render(
      createElement(AgentAvatar, {
        agent: makeAgent({ lifecycle: 'done', needsYou: false }),
      }),
    )
    expect(idle.querySelector('[data-agent-avatar="idle"]')).not.toBeNull()
    expect(idle.querySelector('[data-agent-avatar-status]')).toBeNull()
  })

  it('keeps NeedsYouDot exported with the semantic accent-blue token', () => {
    const host = render(createElement(NeedsYouDot))
    const dot = host.querySelector<HTMLElement>('[data-needs-you-dot]')
    expect(dot).not.toBeNull()
    expect(dot?.style.backgroundColor).toContain('var(--goat2-accent-blue, #0169CC)')
  })
})
