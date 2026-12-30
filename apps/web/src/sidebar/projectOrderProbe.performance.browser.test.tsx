import { it, expect } from 'vitest'
import type { Project } from '@goat2/contracts-rs'
import { publishCardRevision } from '@goat2/client/card-sync'
import { blankCard } from '../host/fakeHost'
import { environmentProjectsOf, sidebarProjectGroupsOf, sidebarProjectLookupOf } from './sidebarProjects'

it.each(['manual', 'updated_at'] as const)('keeps the %s project lookup across background updates', (sortOrder) => {
  const at = '2026-12-01T00:00:00Z'
  const projects = environmentProjectsOf(Array.from({ length: 200 }, (_, n) => ({
    id: 'p' + n, title: 'Project ' + n, workspaceRoot: '/work/p' + n, defaultModelSelection: null,
    scripts: [], createdAt: at, updatedAt: at, deletedAt: null,
  } as unknown as Project)))
  expect(projects).toHaveLength(200)
  const card = (id: string, projectId: string, updatedAt: string) => ({
    ...blankCard(id, 'user', 'activity', at, { botId: null, parent: null, model: 'm', cwd: '/work/' + projectId }),
    projectId, updatedAt,
  })
  const leader = card('leader', 'p1', '2026-12-03T00:00:00Z')
  const other = card('other', 'p2', '2026-12-02T00:00:00Z')
  const background = card('background', 'p1', at)
  const grouping = { sidebarProjectGroupingMode: 'separate' as const, sidebarProjectGroupingOverrides: {} }
  let cards = { leader, other, background }
  const groups = () => sidebarProjectGroupsOf(projects, { cards, sortOrder, grouping })
  const first = groups()
  if (sortOrder === 'updated_at') expect(first[0]?.displayName).toBe('Project 1')
  const lookup = sidebarProjectLookupOf(projects, first)
  let reused = 0
  const start = performance.now()
  for (let i = 0; i < 1000; i++) {
    const next = { ...cards, background: { ...background, title: 'step ' + i } }
    publishCardRevision(cards, next, new Set(['background']))
    cards = next
    if (lookup === sidebarProjectLookupOf(projects, groups())) reused++
  }
  console.log('PROJECT', sortOrder, reused, performance.now() - start)
  const moved = { ...cards, leader: { ...leader, projectId: 'p3' } }
  publishCardRevision(cards, moved, new Set(['leader']))
  cards = moved
  if (sortOrder === 'updated_at') expect(groups().slice(0, 2).map((g) => g.displayName)).toEqual(['Project 3', 'Project 2'])
  else expect(groups().map((g) => g.projectKey)).toEqual(first.map((g) => g.projectKey))
  expect(reused).toBe(1000)
})
