// Perf-R9 (docs/design/devlog/2026-12-12-perf-r9-web-streaming-effects-diet.md): React renders on the threads screen
// while the open thread streams an answer, while a person types in its composer, and with a large diff open in the
// Changes tab beside it. Counted per component by the DevTools-style commit hook (it must load before react-dom).
// Before (goat2 ed6cc456f96): ten streamed deltas re-rendered the whole composer, its banners and the history control
// on each delta (632 renders), and five typed characters re-rendered the whole timeline on each key (143 renders).
import { readRenderCounts, resetRenderCounts, topRenders, type RenderCounts } from '../test/reactRenderCounter'
import '../app.css'
import '../index.css'
import '../lift-entry.css'
import { createRoot, type Root } from 'react-dom/client'
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { preloadWorkspaceRoutes } from '../app/workspaceRoutes.tsx'
import { page, userEvent } from 'vitest/browser'
import { V1I18n } from '~/surfaces.ts'
import { App } from '../App'
import { HostProvider } from '../host/HostProvider'
import { HostClient } from '../host/client'
import { memoryStorage } from '../host/outbox'
import { demoWorld } from '../host/demoWorld'
import { FakeHost } from '../host/fakeHost'
import { withPerfThreads } from '../host/demoPerfThreads'
import type { ClientFrame, DiffFileStat, HostFrame } from '../host/wire'
import { useRightPanelStore } from '../rightPanelStore'
import { rightPanelThreadRef } from '../rightPanel/rightPanelControls'
import { UiStore } from '../ui-state/uiState'

const frames = (n: number) => new Promise<void>((resolve) => { const step = (k: number) => k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1)); step(n) })
/** Waits until React has made no commit for ms. */
async function quiet(ms = 400, limit = 15000) {
  const start = performance.now()
  let last = readRenderCounts().commits
  let since = performance.now()
  while (performance.now() - start < limit) {
    // discipline-allow: test-fixed-sleep -- the poll interval of a bounded wait for React's commit count to settle
    await new Promise((r) => setTimeout(r, 50))
    const now = readRenderCounts().commits
    if (now !== last) { last = now; since = performance.now() } else if (performance.now() - since >= ms) return
  }
  throw new Error('React did not go quiet')
}

/** The composer and what sits around it: none of it shows anything a streamed delta changes. */
const COMPOSER = ['V1ThreadComposer', 'ComposerPromptEditor', 'ComposerPrimaryActionButton', 'ThreadComposerBannerStack', 'StatusBanners', 'ModelChip', 'ContextUsageRing', 'ComposerVoiceControl']
/** The timeline: none of it shows anything a typed character changes. */
const TIMELINE = ['V1ThreadTimeline', 'V1ThreadTimelineBody', 'MessagesTimeline', 'ThreadFind', 'TimelineMinimap', 'TimelineHistoryControl', 'AssistantMessageTimelineRow']
const rendered = (counts: RenderCounts, names: ReadonlyArray<string>) => names.filter((name) => (counts.byName.get(name) ?? 0) > 0).map((name) => name + '=' + counts.byName.get(name))

/** A modified file of pairs removed and added lines in one hunk. */
function bigPatch(path: string, pairs: number): string {
  const out = ['diff --git a/' + path + ' b/' + path, '--- a/' + path, '+++ b/' + path, '@@ -1,' + pairs + ' +1,' + pairs + ' @@']
  for (let i = 0; i < pairs; i++) {
    out.push('-export function handler' + i + '(req: Request): Response { return render(req, "old-' + i + '") }')
    out.push('+export async function handler' + i + '(req: Request): Promise<Response> { return await render(req, "new-' + i + '") }')
  }
  return out.join('\n') + '\n'
}
const DIFF_FILES: DiffFileStat[] = Array.from({ length: 12 }, (_, i) => ({ path: 'src/big' + i + '.ts', previousPath: null, changeType: 'change', additions: 150, deletions: 150 }))

/** The demo host, answering the Changes tab's diff reads with a 3,600-line diff (the fake host has no repository). */
class DiffHost extends FakeHost {
  readonly sentTypes = new Set<string>()
  override send(frame: ClientFrame) {
    this.sentTypes.add(frame.type)
    if (frame.type === 'vcs_diff') {
      queueMicrotask(() => this.emit({ type: 'vcs_diff', reqId: frame.reqId, threadId: frame.threadId, diff: {
        scope: frame.scope, state: 'ready', runId: 'run-1', turn: 1, from: '1'.repeat(40), to: '2'.repeat(40), files: DIFF_FILES,
        totals: { count: DIFF_FILES.length, additions: 1800, deletions: 1800 },
        turns: [{ turn: 1, runId: 'run-1', status: 'ready', capturedAt: '2026-12-04T00:00:00Z' }],
      } } as HostFrame))
      return
    }
    if (frame.type === 'vcs_patch') {
      queueMicrotask(() => this.emit({ type: 'vcs_patch', reqId: frame.reqId, threadId: frame.threadId, patch: { patch: frame.paths.map((p) => bigPatch(p, 150)).join(''), truncated: false } } as HostFrame))
      return
    }
    super.send(frame)
  }
  frame(frame: unknown) { this.emit(frame as HostFrame) }
}

let fake: DiffHost
let client: HostClient
let root: Root
let host: HTMLDivElement
let openId = ''
let answerSeq = 0
/** Components a streamed delta renders on the thread screen (the first test fills it). */
const streamedNames = new Set<string>()
/** Components a typed character renders in the composer (the second test fills it). */
const typedNames = new Set<string>()

// As main.tsx: the bots and threads route chunks (app/workspaceRoutes.tsx) load before the first render.
beforeAll(() => preloadWorkspaceRoutes())

beforeAll(async () => {
  await page.viewport(1440, 900)
  const world = withPerfThreads(demoWorld())
  openId = Object.values(world.threads).find((t) => t.card.status === 'running' && t.card.id.startsWith('perf-thread-'))!.card.id
  fake = new DiffHost(world)
  client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'integration' })
  const ui = new UiStore({ mode: 'threads', threadId: openId, sidebarOpen: true }, null)
  host = document.createElement('div'); host.style.cssText = 'width:1440px;height:900px'; document.body.append(host)
  root = createRoot(host)
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>)
  await vi.waitFor(() => expect(document.querySelector('[data-timeline="' + openId + '"]')).not.toBeNull(), { timeout: 20000 })
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[openId]?.subId).toBeTruthy(), { timeout: 20000 })
  await quiet(700)
}, 60000)

afterAll(() => { root.unmount(); client.close(); host.remove() })

const timeline = () => document.querySelector<HTMLElement>('[data-timeline="' + openId + '"]')
const editor = () => timeline()?.closest('[data-chat-column]')?.querySelector<HTMLElement>('[contenteditable="true"]') ?? null

/** Streams ten deltas of one new answer into the open thread (after a first one that mounts its row) and counts them. */
async function streamTenDeltas(label: string): Promise<{ counts: RenderCounts; last: string }> {
  const subId = client.getSnapshot().state.threads[openId]!.subId!
  const itemId = 'r9-answer-' + answerSeq++
  let text = 'Streaming answer ' + itemId + '. '
  fake.frame({ type: 'text_append', subId, threadId: openId, itemId, offset: 0, text })
  await frames(4); await quiet()
  resetRenderCounts()
  for (let i = 0; i < 10; i++) {
    const delta = itemId + ' word' + i + ' arrives. '
    fake.frame({ type: 'text_append', subId, threadId: openId, itemId, offset: text.length, text: delta })
    text += delta
    await frames(2)
  }
  await quiet()
  const counts = readRenderCounts()
  console.log(label + ': commits=' + counts.commits + ' renders=' + counts.total + ' | ' + topRenders(counts, 40))
  return { counts, last: itemId + ' word9 arrives.' }
}

async function typeFive(label: string): Promise<RenderCounts> {
  const input = editor()
  expect(input).not.toBeNull()
  input!.focus()
  await quiet()
  resetRenderCounts()
  await userEvent.keyboard('hello')
  await frames(4); await quiet()
  const counts = readRenderCounts()
  console.log(label + ': commits=' + counts.commits + ' renders=' + counts.total + ' | ' + topRenders(counts, 40))
  return counts
}

it('a streamed delta re-renders the timeline only: the composer, its banners and the history control stay as they are', async () => {
  const { counts, last } = await streamTenDeltas('stream 10 deltas')
  for (const name of counts.byName.keys()) streamedNames.add(name)
  // The person sees the answer grow to its last word.
  await vi.waitFor(() => expect(timeline()?.textContent).toContain(last))
  expect(rendered(counts, COMPOSER), topRenders(counts, 40)).toEqual([])
  expect(counts.byName.get('TimelineHistoryControl') ?? 0).toBe(0)
  // ed6cc456f96: 632 renders; after: 382 here.
  expect(counts.total, topRenders(counts, 40)).toBeLessThan(450)
})

it('a typed character re-renders the composer only, never the timeline', async () => {
  const counts = await typeFive('type 5 characters')
  for (const name of counts.byName.keys()) typedNames.add(name)
  expect(editor()?.textContent).toContain('hello')
  expect(rendered(counts, TIMELINE), topRenders(counts, 40)).toEqual([])
  expect(counts.byName.get('StatusBanners') ?? 0).toBe(0)
  // ed6cc456f96: 143 renders; after: 69 here.
  expect(counts.total, topRenders(counts, 40)).toBeLessThan(100)
  // Leave the composer empty for the next test.
  await userEvent.keyboard('{Backspace}{Backspace}{Backspace}{Backspace}{Backspace}')
  await quiet()
})

it('with a 3,600-line diff open in the Changes tab, streaming and typing leave the diff as it is', async () => {
  resetRenderCounts()
  useRightPanelStore.getState().open(rightPanelThreadRef(openId), 'diff')
  await vi.waitFor(() => expect(fake.sentTypes.has('vcs_patch')).toBe(true), { timeout: 20000 })
  await vi.waitFor(() => expect(document.querySelector('[data-right-panel] [data-changes-frontier-filters]')).not.toBeNull(), { timeout: 20000 })
  // The file patches load after the filter bar, file by file, and each file header draws its hunk actions once its
  // patch is in. On a slow runner React can sit still for longer than quiet's window between the two (ci:full
  // 48892469398 saw DiffPanel without HunkActionsMenu), so wait for the hunk actions before letting React settle.
  await vi.waitFor(() => expect(readRenderCounts().byName.get('HunkActionsMenu') ?? 0).toBeGreaterThan(0), { timeout: 10000 })
  await frames(10); await quiet(700)
  const opened = readRenderCounts()
  // What the open Changes tab drew (its diff among it), without what the thread screen draws on a delta or a key anyway.
  const diffTab = [...opened.byName.keys()].filter((name) => !streamedNames.has(name) && !typedNames.has(name))
  console.log('diff tab opened: ' + diffTab.length + ' components | ' + topRenders(opened, 40))
  expect(diffTab).toContain('DiffPanel')
  expect(diffTab).toContain('HunkActionsMenu')
  const { counts, last } = await streamTenDeltas('stream with diff open')
  await vi.waitFor(() => expect(timeline()?.textContent).toContain(last))
  // V1ChangesSurface reads the thread's view (its revision follows the log); everything it draws keeps its props.
  expect(diffTab.filter((name) => name !== 'V1ChangesSurface' && (counts.byName.get(name) ?? 0) > 0), topRenders(counts, 60)).toEqual([])
  const typed = await typeFive('type with diff open')
  expect(diffTab.filter((name) => (typed.byName.get(name) ?? 0) > 0), topRenders(typed, 40)).toEqual([])
  expect(rendered(typed, TIMELINE)).toEqual([])
})
