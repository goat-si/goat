// Wave 6 PR-049: the sidebar row's hover card speaks the app's language.
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, expect, it } from 'vitest'
import { loadWebLocale, setWebLocaleForTest } from '~/i18n/index'
import { SidebarThreadTooltip } from '../components/sidebar/SidebarThreadRow'
import { Tooltip, TooltipTrigger } from '../components/ui/tooltip'
import type { SidebarThreadSummary } from '../types'

afterEach(() => { setWebLocaleForTest(null) })

const thread = {
  title: 'Fix flaky auth redirect test',
  environmentId: 'env-1',
  branch: 'feature/auth-redirect',
  pullRequests: [],
  providerInstanceHistory: ['claude-old', 'codex'],
  runtime: { providerName: 'Codex', lastError: 'quota', lastErrorClass: 'usage_limit' },
} as unknown as SidebarThreadSummary

it('shows branch mismatch, handoff, terminal and usage-limit lines in Japanese', async () => {
  await loadWebLocale('ja'); setWebLocaleForTest('ja')
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  try {
    await act(async () => root.render(
      <Tooltip open>
        <TooltipTrigger render={<button type="button">row</button>} />
        <SidebarThreadTooltip
          thread={thread} project={null} projectDisplayName={null} environmentLabel={null} environmentMachine="laptop"
          providerEntry={null} providerEntryByInstanceId={new Map()} showInstanceBadge={false}
          modelInstanceId="codex" modelLabel="GPT" branchMismatch={{ threadBranch: 'feature/auth-redirect', currentBranch: 'main' }}
          terminalStatus={{ label: 'Terminal process running', colorClass: 'text-success', pulse: false }} terminalProcessCount={3}
        />
      </Tooltip>,
    ))
    await expect.poll(() => document.querySelector('[data-slot="tooltip-popup"]')?.textContent ?? '').toContain('別のブランチ')
    const text = document.querySelector('[data-slot="tooltip-popup"]')!.textContent!
    expect(text).toContain('claude-old から引き継ぎ')
    expect(text).toContain('ターミナルプロセス 3 件が実行中')
    expect(text).toContain('利用上限に達しました')
    expect(text).not.toMatch(/checked out|Handed off|processes running|Usage limit/)
  } finally { act(() => root.unmount()); host.remove() }
})
