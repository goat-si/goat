import '../../../../app.css'
import '../../../index.css'
import '../../v1-entry.css'
import { act, createElement, startTransition, Suspense, useLayoutEffect, useRef } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { scopedThreadKey, scopeThreadRef } from '@goat2/client-runtime/environment'
import { ThreadId } from '@goat2/contracts'
import { GOAT2_ENVIRONMENT_ID } from '../environment.ts'
import { line } from '../../../../host/fakeHost.ts'
import { deriveTimelineEntriesFromVisibleTurnItems } from '../../../session-logic.ts'
import { projectGoat2Lines } from './projectThread.ts'

const observed = vi.hoisted(() => ({ nextMount: 0, commits: [] as Array<{ mount: number; label: string | null; index: number | null; atEnd: boolean }>, live: null as null | (() => { index: number | null; atEnd: boolean }) }))
vi.mock('../../../components/chat/TimelineMinimap.tsx', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../components/chat/TimelineMinimap.tsx')>()
  function Probe(props: React.ComponentProps<typeof actual.TimelineMinimap>) {
    const mount = useRef(0)
    if (!mount.current) mount.current = ++observed.nextMount
    useLayoutEffect(() => {
      observed.live = () => { const v = props.positionSource?.getSnapshot(); return v && v.data === props.positionData ? v : { index: props.currentIndex, atEnd: props.atEnd } }
      const snapshot = props.positionSource?.getSnapshot()
      const position = snapshot?.data === props.positionData ? snapshot : null
      observed.commits.push({ mount: mount.current, label: props.items[0]?.userText ?? null, index: position?.index ?? props.currentIndex, atEnd: position?.atEnd ?? props.atEnd })
    })
    return createElement(actual.TimelineMinimap, props)
  }
  return { ...actual, TimelineMinimap: Probe }
})
import { MessagesTimeline } from '../../../components/chat/MessagesTimeline.tsx'

const at = '2026-12-01T00:00:00.000Z'
function entries(thread: string) {
  const lines = Array.from({ length: 6 }, (_, i) => [
    line(i * 2 + 1, at, { type: 'input.accepted', inputId: `${thread}-${i}`, text: `${thread} turn ${i} ${'long message '.repeat(60)}`, from: { kind: 'user' }, mode: 'followup', clientRequestId: `${thread}-${i}` }),
    line(i * 2 + 2, at, { type: 'run.started', runId: `${thread}-run-${i}`, inputIds: [`${thread}-${i}`], generation: 1, engineRef: null }),
  ]).flat()
  return deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projectGoat2Lines(thread, lines).visibleTurnItems, optimisticMessages: [] })
}
const key = (thread: string) => scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(thread)))
const noop = () => {}
async function until(condition: () => boolean) {
  const deadline = performance.now() + 10000
  while (!condition()) {
    if (performance.now() > deadline) throw new Error('minimap condition not met')
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
  }
}
let root: ReturnType<typeof createRoot> | undefined
let host: HTMLDivElement | undefined
afterEach(() => { root?.unmount(); host?.remove(); root = undefined; host = undefined; observed.commits.length = 0 })

it('does not carry one thread’s minimap position into the first commit of another', async () => {
  host = document.createElement('div'); host.style.cssText = 'height:400px;width:1200px'; document.body.append(host); root = createRoot(host)
  const base: React.ComponentProps<typeof MessagesTimeline> = {
    isWorking: false, activeTurnInProgress: false, listRef: { current: null }, timelineEntries: entries('first'), latestRun: null,
    turnDiffSummaries: [], routeThreadKey: key('first'), onOpenThread: noop, supportsConversationRollback: false,
    isRevertingCheckpoint: false, onImageExpand: noop, activeThreadEnvironmentId: GOAT2_ENVIRONMENT_ID,
    markdownCwd: undefined, resolvedTheme: 'light', timestampFormat: 'locale', workspaceRoot: undefined, runs: [],
    anchorMessageId: null, onAnchorReady: noop, onAnchorSizeChanged: noop, contentInsetEndAdjustment: 0,
    onIsAtEndChange: noop, liveFollowEnabled: false, emptyPlaceholderInset: 0, onRevertToTurnCount: noop, onRollbackCheckpoint: noop,
  }
  let attempted = 0
  const pending = new Promise<void>(() => {})
  const Suspender = ({ blocked }: { blocked: boolean }) => {
    if (blocked) { attempted++; throw pending }
    return null
  }
  const tree = (props: React.ComponentProps<typeof MessagesTimeline>, blocked = false) => createElement(Suspense, { fallback: null }, createElement(MessagesTimeline, props), createElement(Suspender, { blocked }))
  await act(async () => root!.render(tree(base)))
  await until(() => observed.commits.some((c) => c.label?.startsWith('first turn') === true) && observed.live?.().index !== null && observed.live?.().atEnd === true)
  const second = { ...base, routeThreadKey: key('second'), timelineEntries: entries('second') }
  const previous = observed.commits.filter((c) => c.label?.startsWith('first turn')).at(-1)!
  const committedPosition = observed.live!()
  await act(async () => { startTransition(() => root!.render(tree(second, true))) })
  await until(() => attempted > 0)
  expect(observed.live!()).toEqual(committedPosition)
  observed.commits.length = 0
  await act(async () => root!.render(tree(second)))
  await until(() => observed.commits.some((c) => c.label?.startsWith('second turn') === true))
  const firstCommit = observed.commits.find((c) => c.label?.startsWith('second turn'))!
  // A remount would mask cross-thread leakage; exercise the same mounted minimap.
  expect(firstCommit.mount).toBe(previous.mount)
  expect({ index: firstCommit.index, atEnd: firstCommit.atEnd }).toEqual({ index: null, atEnd: false })
  await until(() => observed.live?.().index !== null && observed.live?.().atEnd === true)
  observed.commits.length = 0
  await act(async () => root!.render(tree({ ...second, timelineEntries: entries('replacement') })))
  await until(() => observed.commits.some((c) => c.label?.startsWith('replacement turn') === true))
  const replacementCommit = observed.commits.find((c) => c.label?.startsWith('replacement turn'))!
  expect({ index: replacementCommit.index, atEnd: replacementCommit.atEnd }).toEqual({ index: null, atEnd: false })
  await until(() => observed.live?.().index !== null && observed.live?.().atEnd === true)
})
