import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { expect, it } from 'vitest'
import { page, userEvent } from 'vitest/browser'
import { UsageRing } from '../../../../agents/UsageRing'
import type { UsageSelection } from '../../../../agents/usageSelection'

it('shows its size, reading states and accessible activation', async () => {
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const value: UsageSelection = { state: 'value', stale: false, checkedAt: '2026-11-30T00:00:00Z', label: 'Primary', kind: 'primary', remainingPercent: 19, low: true, exhausted: false, resetsAt: null }
  const render = (usage: UsageSelection) => flushSync(() => root.render(<UsageRing usage={usage} />))
  try {
    render(value)
    const button = host.querySelector('button')!
    expect(button.getBoundingClientRect().width).toBe(28)
    expect(button.querySelector('svg')!.getAttribute('height')).toBe('28')
    expect(button.querySelectorAll('circle')[1]!.getAttribute('stroke')).toBe('#555')
    render({ ...value, remainingPercent: 0, exhausted: false })
    expect(button.querySelector('circle')!.getAttribute('stroke')).toBe('#555')
    render({ ...value, remainingPercent: 40, exhausted: true })
    expect(button.querySelector('circle')!.getAttribute('stroke')).toBe('#555')
    render(value)
    button.focus()
    await expect.poll(() => host.querySelector('[role=tooltip]')?.textContent).toContain('19% left')
    await userEvent.keyboard('{Enter}')
    await expect.poll(() => host.querySelector('[role=status]')?.textContent).toContain('Usage board is not available yet')
    render({ ...value, stale: true })
    expect(button.getAttribute('aria-label')).toContain('stale')
    render({ ...value, state: 'unavailable' })
    expect(button.getAttribute('aria-label')).toContain('unavailable')
    render({ ...value, state: 'unknown' })
    expect(button.getAttribute('aria-label')).toContain('unknown')
  } finally { root.unmount(); host.remove() }
})
it('gives its room to the model chip below the minimum composer footer width and returns when it widens', async () => {
  const footer = document.createElement('div')
  footer.setAttribute('data-chat-composer-footer', 'true')
  footer.style.cssText = 'display:flex;width:340px'
  document.body.append(footer)
  const root = createRoot(footer)
  const usage: UsageSelection = { state: 'value', stale: false, checkedAt: '2026-11-30T00:00:00Z', label: 'Primary', kind: 'primary', remainingPercent: 60, low: false, exhausted: false, resetsAt: null }
  try {
    flushSync(() => root.render(<UsageRing usage={usage} />))
    await expect.poll(() => footer.querySelector('[data-usage-ring-hidden]')).not.toBeNull()
    expect(footer.querySelector('button')).toBeNull()
    footer.style.width = '600px'
    await expect.poll(() => footer.querySelector('button')).not.toBeNull()
    expect(footer.querySelector('button')!.getBoundingClientRect().width).toBe(28)
  } finally { root.unmount(); footer.remove() }
})
