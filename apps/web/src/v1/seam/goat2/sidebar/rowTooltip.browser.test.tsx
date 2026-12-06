import { readRenderCounts, resetRenderCounts } from '../../../../test/reactRenderCounter'
import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { V1I18n } from '@v1/surfaces'
import { App } from '../../../../App'
import { HostProvider } from '../../../../host/HostProvider'
import { HostClient } from '../../../../host/client'
import { memoryStorage } from '../../../../host/outbox'
import { demoWorld } from '../../../../host/demoWorld'
import { FakeHost } from '../../../../host/fakeHost'
import { withOwnerLoad } from '../../../../host/demoOwnerLoad'
import { UiStore } from '../../../../ui-state/uiState'

it('defers closed sidebar popups and preserves detail and settlement interactions', async () => {
  await page.viewport(1440, 900)
  const away = document.createElement('div'); away.style.cssText = 'position:fixed;right:0;bottom:0;width:20px;height:20px;z-index:999999'; away.dataset.testid = 'pointer-away'; document.body.append(away)
  await userEvent.hover(page.getByTestId('pointer-away'))
  const fake = new FakeHost(withOwnerLoad(demoWorld()))
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: null, sidebarOpen: true }, null)
  const host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  const root = createRoot(host)
  try {
    resetRenderCounts()
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
    await vi.waitFor(() => expect(document.querySelectorAll('[data-testid="sidebar-row-card"]').length).toBeGreaterThan(5), { timeout: 20000 })
    await new Promise((resolve) => setTimeout(resolve, 500))
    const counts = readRenderCounts()
    const details = counts.byName.get('SidebarThreadTooltip') ?? 0
    console.log('closed row details renders=' + details + ' TooltipPopup=' + (counts.byName.get('TooltipPopup') ?? 0))
    expect(details).toBe(0)
    expect(counts.byName.get('TooltipPopup') ?? 0).toBeLessThan(100)
    const rows = [...document.querySelectorAll<HTMLElement>('[data-testid="sidebar-row-card"]')]
    const row = rows.find((el) => { const r = el.getBoundingClientRect(); return r.top > 0 && r.bottom < 850 })!
    expect(row).toBeDefined()
    const title = row.querySelector('span.truncate')!.textContent!
    const openPopup = () => document.querySelector<HTMLElement>('[data-slot="tooltip-popup"][data-open]')
    // The very first open is keyboard driven; the trigger keeps focus and its accessible name.
    const accessibleName = row.getAttribute('aria-label')
    expect(accessibleName).toBeTruthy()
    await userEvent.keyboard('{Tab}')
    row.focus()
    await vi.waitFor(() => expect(openPopup()?.textContent).toContain(title), { timeout: 3000 })
    expect(document.activeElement).toBe(row)
    expect(row.getAttribute('aria-label')).toBe(accessibleName)
    await userEvent.keyboard('{Escape}')
    await vi.waitFor(() => expect(openPopup()).toBeNull())
    await userEvent.hover(row.querySelector('span.truncate')!)
    await vi.waitFor(() => expect(openPopup()?.textContent).toContain(title), { timeout: 3000 })
    const action = row.querySelector<HTMLButtonElement>('button[aria-label="Mark done"], button[aria-label="Reopen"]')!
    expect(action).not.toBeNull()
    const label = action.getAttribute('aria-label')!
    await userEvent.hover(action)
    await vi.waitFor(() => expect(openPopup()?.textContent?.trim()).toBe(label), { timeout: 3000 })
    await userEvent.keyboard('{Escape}')
    await vi.waitFor(() => expect(openPopup()).toBeNull())
    await userEvent.hover(row.querySelector('span.truncate')!)
    await userEvent.hover(action)
    await vi.waitFor(() => expect(openPopup()?.textContent?.trim()).toBe(label), { timeout: 3000 })
    await userEvent.keyboard('{Escape}')
    await vi.waitFor(() => expect(openPopup()).toBeNull())
    await userEvent.hover(away)
    await userEvent.keyboard('{Tab}')
    action.focus()
    await vi.waitFor(() => expect(openPopup()?.textContent?.trim()).toBe(label), { timeout: 3000 })
    await userEvent.keyboard('{Escape}')
    await vi.waitFor(() => expect(openPopup()).toBeNull())
    const previousThread = ui.get().threadId
    const id = row.getAttribute('data-sidebar-row')!.split(':').at(-1)!
    await userEvent.click(action)
    expect(ui.get().threadId).toBe(previousThread)
    await vi.waitFor(() => expect(client.getSnapshot().state.cards[id]?.settledOverride).toBe(label === 'Mark done' ? 'settled' : 'active'))
    await userEvent.hover(away)

  } finally { root.unmount(); client.close(); host.remove(); away.remove() }
}, 15000)
