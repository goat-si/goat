import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost } from '../../../../host/fakeHost'
import { demoProviderEntries, FakeProviders } from '../../../../host/fakeProviders'
import { memoryStorage } from '../../../../host/outbox'
import { ProvidersProvider } from '../../../../providers/context'
import { hostProviderPort } from '../../../../providers/hostProviderPort'
import { ThreadColumn } from '../../../../threads/ThreadMode'

const at = '2026-11-30T00:00:00Z'

async function mount(started: boolean) {
  const entries = demoProviderEntries(at)
  for (const [id, used] of [['codex', 20], ['codex-2', 70]] as const) {
    entries.find(e => e.instanceId === id)!.usage = { providerInstanceId: id, checkedAt: at, windows: [{ id: 'session', kind: 'session', label: id, usedPercent: used }] }
  }
  const world = demoWorld()
  const card = world.threads['t-reviewer']!.card
  card.engine.modelSelection = { instanceId: 'codex-2', model: 'gpt-6.1-sol' }
  const fake = new FakeHost({ ...world, providers: new FakeProviders(entries) })
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'test' })
  const port = hostProviderPort(client)
  // A desktop-width composer: below USAGE_RING_MIN_FOOTER_WIDTH the ring gives its room to the model chip.
  await page.viewport(1100, 800)
  const host = document.createElement('div')
  host.style.width = '900px'
  document.body.append(host)
  const root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(at), desktop: false, build: null }}><ProvidersProvider port={port}><ThreadColumn card={started ? card : null} onStarted={() => {}} /></ProvidersProvider></HostProvider>)
  const ring = () => host.querySelector<HTMLButtonElement>('button[aria-label^="Usage "]')!
  await vi.waitFor(() => expect(ring()?.getAttribute('aria-label')).toContain(started ? '30% left' : '80% left'))
  const sub = fake.received.find(f => f.type === 'subscribe_providers')!
  if (sub.type !== 'subscribe_providers') throw new Error('missing subscription')
  const emit = (frame: unknown) => (fake as unknown as { emit: (frame: unknown) => void }).emit(frame)
  return { host, root, client, port, fake, entries, ring, subId: sub.subId, emit }
}

it('uses the draft selection, changes instance with the picker, and clears usage on a later frame', async () => {
  const t = await mount(false)
  try {
    expect(t.host.querySelector('[data-model-chip]')?.nextElementSibling?.contains(t.ring())).toBe(true)
    t.host.querySelector<HTMLButtonElement>('[data-model-chip] button')!.click()
    await vi.waitFor(() => expect(t.host.querySelector('[aria-label="Codex · Work"]')).not.toBeNull())
    t.host.querySelector<HTMLButtonElement>('[aria-label="Codex · Work"]')!.click()
    await vi.waitFor(() => expect([...t.host.querySelectorAll('[role="listitem"] button')].some(b => b.textContent === 'GPT-6.1 Terra')).toBe(true))
    ;[...t.host.querySelectorAll<HTMLButtonElement>('[role="listitem"] button')].find(b => b.textContent === 'GPT-6.1 Terra')!.click()
    await vi.waitFor(() => expect(t.ring().getAttribute('aria-label')).toContain('30% left'))
    expect(t.host.querySelector('[data-model-chip] button')?.getAttribute('aria-label')).toContain('gpt-6.1-terra')
    const entries = t.entries.map(({ usage: _usage, ...entry }) => entry)
    t.emit({ type: 'providers', subId: t.subId, providers: entries })
    await vi.waitFor(() => expect(t.ring().getAttribute('aria-label')).toContain('unknown'))
  } finally { t.root.unmount(); t.port.dispose(); t.client.close(); t.host.remove() }
})

it('uses the started card selection and shows stale history on disconnect and unavailable on refusal', async () => {
  const t = await mount(true)
  try {
    expect(t.host.querySelector('[data-model-chip]')?.nextElementSibling?.contains(t.ring())).toBe(true)
    t.fake.drop()
    await vi.waitFor(() => expect(t.ring().getAttribute('aria-label')).toContain('stale'))
    expect(t.ring().getAttribute('aria-label')).toContain('30% left')
    t.fake.reconnect()
    await vi.waitFor(() => expect(t.fake.received.filter(f => f.type === 'subscribe_providers').length).toBeGreaterThan(1))
    const sub = t.fake.received.filter(f => f.type === 'subscribe_providers').at(-1)!
    if (sub.type !== 'subscribe_providers') throw new Error('missing subscription')
    t.emit({ type: 'error', subId: sub.subId, code: 'not_available', message: 'not served' })
    await vi.waitFor(() => expect(t.ring().getAttribute('aria-label')).toContain('unavailable'))
  } finally { t.root.unmount(); t.port.dispose(); t.client.close(); t.host.remove() }
})
