// Jun 2026-11-30: v1's timeline minimap is hover-only in GOAT 2 (seam rule in v1-entry.css). It used to stay visible
// beside the first message whenever the side gutter was wide, which read as a stray "☰/=".
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld, withMinimapTurns } from '../../../../host/demoWorld'
import { FakeHost } from '../../../../host/fakeHost'
import { ThreadMode } from '../../../../threads/ThreadMode'
import { DEFAULT_UI } from '../../../../ui-state/uiState'
import '../../../../app.css'

it('keeps the wide-gutter minimap invisible until its rail is hovered', async () => {
  await page.viewport(1440, 900)
  const client = new HostClient(new FakeHost(withMinimapTurns(demoWorld())), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root = createRoot(host)
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: 'threads', threadId: 't-billing' }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>)
    await vi.waitFor(() => expect(document.querySelectorAll('[data-minimap-strip]').length).toBe(3), { timeout: 5000 })
    const minimap = document.querySelector<HTMLElement>('[data-testid="timeline-minimap"]')!
    await vi.waitFor(() => expect(minimap.dataset.persistentGutter).toBe('true'))
    await vi.waitFor(() => expect(getComputedStyle(minimap).opacity).toBe('0'))
    await userEvent.hover(document.querySelector<HTMLElement>('[data-minimap-strip]')!)
    await vi.waitFor(() => expect(getComputedStyle(minimap).opacity).toBe('1'))
    await userEvent.unhover(document.querySelector<HTMLElement>('[data-minimap-strip]')!)
    await vi.waitFor(() => expect(getComputedStyle(minimap).opacity).toBe('0'))
  } finally { root.unmount(); client.close(); host.remove() }
})
