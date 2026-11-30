import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { expect, it } from 'vitest'
import { HostClient } from '../../../../host/client'
import { FakeHost } from '../../../../host/fakeHost'
import { FakeProviders, demoProviderEntries } from '../../../../host/fakeProviders'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { hostProviderPort } from '../../../../providers/hostProviderPort'
import { ProvidersProvider, useProviderEntries, useProviderFeed } from '../../../../providers/context'

const AT = '2026-11-29T00:00:00.000Z'
const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms))

it('a replaced provider port never shows the previous port\'s list or feed, even for one render', async () => {
  const client = (connect: 'open' | 'never') => new HostClient(new FakeHost({ ...demoWorld(), providers: new FakeProviders(demoProviderEntries(AT), undefined, { now: () => AT, stepMs: 2 }) }, { connect }), { outbox: memoryStorage(), cache: null, demo: 'test' })
  const portA = hostProviderPort(client('open'))
  const portB = hostProviderPort(client('never'))
  const renders: { entries: number | null; feed: string | null }[] = []
  function Probe() {
    const entries = useProviderEntries()
    const feed = useProviderFeed()
    renders.push({ entries: entries?.length ?? null, feed: feed?.status ?? null })
    return null
  }
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<ProvidersProvider port={portA}><Probe /></ProvidersProvider>))
    for (let i = 0; i < 50 && !(renders.at(-1)?.entries); i++) await tick(10)
    expect(renders.at(-1)?.entries).toBeGreaterThan(0)
    expect(renders.at(-1)?.feed).toBe('live')
    const before = renders.length
    flushSync(() => root.render(<ProvidersProvider port={portB}><Probe /></ProvidersProvider>))
    expect(renders.slice(before).every((r) => r.entries === null && r.feed !== 'live')).toBe(true)
  } finally { root.unmount(); host.remove(); portA.dispose(); portB.dispose() }
})
