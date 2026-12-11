import { readRenderCounts, resetRenderCounts } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, expect, it } from 'vitest'
import type { Project } from '@goat2/contracts-rs'
import { DEFAULT_CLIENT_SETTINGS } from '@goat2/contracts/settings'
import { project__example } from '../../../../packages/contracts-rs/test/fixtures.gen.ts'
import type { HostClient } from '../host/client.ts'
import { HostProvider } from '../host/HostProvider.tsx'
import { blankCard } from '../host/fakeHost.ts'
import { __setClientSettingsForTests } from '../hooks/useSettings.ts'
import { V1I18n } from '../i18n.tsx'
import { clearThreadSidebarScope, setThreadSidebarScopeKeys, ThreadSidebarHeader } from './ThreadSidebarHeader.tsx'
import { environmentProjectsOf, sidebarProjectGroupsOf } from './sidebarProjects.ts'
import { quiet, until } from '../perf/ownerLoadProbe.ts'

let root: Root | undefined
const container = document.createElement('div')
document.body.append(container)
const at = '2026-11-29T00:00:00Z'
const projects = ['a', 'b'].map((id) => ({ ...project__example, id, title: id.toUpperCase(), workspaceRoot: `/work/${id}` }) as unknown as Project)
const card = (id: string, updatedAt: string) => ({ ...blankCard(id, 'user', id, at, { botId: null, parent: null, model: 'm', cwd: `/work/${id}` }), projectId: id, updatedAt })
let cards = { a: card('a', '2026-12-01T00:00:00Z'), b: card('b', '2026-12-02T00:00:00Z') }
const listeners = new Set<() => void>()
const client = { getSnapshot: () => ({ state: { cards } }), subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn) }, setDocumentHidden: () => {} } as unknown as HostClient
const publish = (id: 'a' | 'b', time: string) => { cards = { ...cards, [id]: card(id, time) }; for (const listener of listeners) listener() }
const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarProjectSortOrder: 'updated_at' })
const optionLabels = () => [...document.querySelectorAll('[role="option"] span.min-w-0.flex-1')].map((node) => node.textContent?.trim()).filter((label) => label !== 'All projects')
const renderHeader = (items: readonly Project[]) => root?.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><ThreadSidebarHeader projects={items} onNewThread={() => {}} onOpenThread={() => {}} /></V1I18n></HostProvider>)
afterAll(() => { root?.unmount(); clearThreadSidebarScope(); restore[Symbol.dispose](); container.remove() })

it('keeps the closed header quiet and opens in the current activity order', async () => {
  root = createRoot(container)
  renderHeader(projects)
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project"]'))
  await quiet(100)
  resetRenderCounts()
  publish('a', '2026-12-03T00:00:00Z')
  await quiet(100)
  expect(readRenderCounts().byName.get('ThreadSidebarHeader') ?? 0).toBe(0)
  expect(readRenderCounts().byName.get('ComboboxTrigger') ?? 0).toBe(0)
  container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project"]')?.click()
  await until(() => document.querySelectorAll('[role="option"]').length >= 4, 3000)
  expect(optionLabels()).toEqual(['A', 'B'])
  publish('b', '2026-12-04T00:00:00Z')
  await until(() => optionLabels().join(',') === 'B,A', 3000)
  const aOption = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((node) => node.querySelector('span.min-w-0.flex-1')?.textContent === 'A')
  aOption?.click()
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project: A"]'), 3000)
  await until(() => !document.querySelector('input[aria-label="Search projects"]'), 3000)
  await quiet(100)
  resetRenderCounts()
  publish('a', '2026-12-05T00:00:00Z')
  await quiet(100)
  expect(readRenderCounts().byName.get('ThreadSidebarHeader') ?? 0).toBe(0)
  expect(readRenderCounts().byName.get('ComboboxTrigger') ?? 0).toBe(0)
  container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project: A"]')?.click()
  await until(() => optionLabels().join(',') === 'A,B', 3000)
  const search = document.querySelector<HTMLInputElement>('input[aria-label="Search projects"]')
  expect(search).not.toBeNull()
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
  setter?.call(search, 'B')
  search?.dispatchEvent(new Event('input', { bubbles: true }))
  await until(() => optionLabels().join(',') === 'B', 3000)
  search?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await until(() => !document.querySelector('input[aria-label="Search projects"]'), 3000)
  const groups = sidebarProjectGroupsOf(environmentProjectsOf(projects), { sortOrder: 'manual' })
  setThreadSidebarScopeKeys(groups.map((group) => group.projectKey))
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project: A, B"]'), 3000)
  publish('b', '2026-12-06T00:00:00Z')
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project: B, A"]'), 3000)
  // Projects with no chosen icon or repo logo draw a neutral folder (#5277), so the stacked badges carry no text: the
  // closed trigger shows one badge per scoped project, and the order lives in its label (B before A, above) and the list.
  const scopedTrigger = container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project: B, A"]')
  expect(scopedTrigger?.querySelectorAll('[data-project-icon]').length).toBe(2)
  scopedTrigger?.click()
  await until(() => optionLabels().join(',') === 'B,A', 3000)
  document.querySelector<HTMLInputElement>('input[aria-label="Search projects"]')?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await until(() => !document.querySelector('input[aria-label="Search projects"]'), 3000)
  renderHeader(projects.map((project) => project.id === 'b' ? { ...project, title: 'Beta' } : project))
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project: Beta, A"]'), 3000)
  container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project: Beta, A"]')?.click()
  await until(() => optionLabels().join(',') === 'Beta,A', 3000)
  const input = document.querySelector<HTMLInputElement>('input[aria-label="Search projects"]')
  setter?.call(input, 'Beta')
  input?.dispatchEvent(new Event('input', { bubbles: true }))
  await until(() => optionLabels().join(',') === 'Beta', 3000)
  input?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
  input?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project: Beta"]'), 3000)
  root.unmount()
  expect(listeners.size).toBe(0)
  publish('a', '2026-12-07T00:00:00Z')
  root = createRoot(container)
  renderHeader(projects)
  await until(() => !!container.querySelector('button[aria-label="Filter threads by project: B"]'), 3000)
  container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project: B"]')?.click()
  await until(() => optionLabels().join(',') === 'A,B', 3000)
})
