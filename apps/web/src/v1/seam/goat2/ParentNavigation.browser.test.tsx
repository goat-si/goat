import '../../../app.css'
import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { HostProvider } from '../../../host/HostProvider'
import { HostClient } from '../../../host/client'
import { memoryStorage } from '../../../host/outbox'
import { demoWorld } from '../../../host/demoWorld'
import { FakeHost } from '../../../host/fakeHost'
import { ThreadMode } from '../../../threads/ThreadMode'
import { DEFAULT_UI } from '../../../ui-state/uiState'

for (const action of ['breadcrumb', 'divider'] as const) it(`opens the parent from the ${action} and hides both on the parent`, async () => {
  await page.viewport(1440, 900)
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root = createRoot(host)
  function App() {
    const [ui, update] = useState({ ...DEFAULT_UI, mode: 'threads' as const, threadId: 't-review-7712' as string | null })
    return <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={ui} setUi={(patch) => update((prev) => ({ ...prev, ...(typeof patch === 'function' ? patch(prev) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>
  }
  try {
    root.render(<App />)
    await vi.waitFor(() => expect(document.querySelector('[data-timeline="t-review-7712"]')).not.toBeNull(), { timeout: 10000 })
    const crumb = page.getByRole('navigation', { name: 'Thread breadcrumb' }).getByRole('button', { name: 'Reviewer' })
    const divider = page.getByRole('button', { name: 'Open parent thread' })
    await expect.element(crumb).toBeVisible()
    await expect.element(page.getByText('Subagent of')).toBeVisible()
    await expect.element(divider).toBeVisible()
    await userEvent.click(action === 'breadcrumb' ? crumb : divider)
    await vi.waitFor(() => expect(document.querySelector('[data-thread-header-title]')?.textContent).toBe('Reviewer'))
    await expect.element(page.getByRole('button', { name: 'Open parent thread' })).not.toBeInTheDocument()
    expect(document.querySelector('[data-thread-header] button')).toBeNull()
  } finally { root.unmount(); client.close(); host.remove() }
})
