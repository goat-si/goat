import { afterEach, expect, it } from 'vitest'
import { selectThreadRightPanelState, useRightPanelStore, migratePersistedRightPanelState } from '../rightPanelStore'
import { rightPanelThreadRef } from './V1ThreadRightPanel'
import { reopenClosedRightPanelView } from './reopenClosedTab'

const ref = rightPanelThreadRef('agents-store-test')
afterEach(() => useRightPanelStore.getState().removeThread(ref))

it('keeps one tab, updates selection, and closes and reopens it', () => {
  const store = useRightPanelStore.getState()
  store.openAgents(ref, 'first')
  store.openAgents(ref, 'second')
  let state = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref)
  expect(state.surfaces).toEqual([{ id: 'agents', kind: 'agents', selectedAgentKey: 'second', selectionRevision: 2 }])
  expect(state.activeSurfaceId).toBe('agents')
  store.closeSurface(ref, 'agents')
  store.openAgents(ref)
  state = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref)
  expect(state.surfaces).toEqual([{ id: 'agents', kind: 'agents' }])
  expect(state.isOpen).toBe(true)
  store.openAgents(ref, undefined, undefined, true)
  store.openAgents(ref, undefined, undefined, true)
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toEqual([{ id: 'agents', kind: 'agents', history: true, selectionRevision: 2 }])
  store.closeSurface(ref, 'agents')
  expect(reopenClosedRightPanelView(id => ({ known: id === ref.threadId, hasWorkspace: false }))).toBe(ref.threadId)
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toMatchObject([{ kind: 'agents', history: true }])
})

it('keeps valid persisted agents and rejects invalid identities', () => {
  const result = migratePersistedRightPanelState({ byThreadKey: { thread: { isOpen: true, activeSurfaceId: 'agents', surfaces: [{ id: 'agents', kind: 'agents', selectedAgentKey: 'native' }, { id: 'bad', kind: 'agents' }] } } })
  expect(result.byThreadKey.thread?.surfaces).toEqual([{ id: 'agents', kind: 'agents', selectedAgentKey: 'native' }])
})
