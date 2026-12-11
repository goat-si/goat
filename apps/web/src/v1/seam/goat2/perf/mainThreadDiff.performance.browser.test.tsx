// PERF-P1-04 (docs/lanes/goat2_perf_workers.md): main-thread long tasks (> 50 ms) when the Changes tab opens a
// 5,000-line diff (the lifted v1 DiffPanel over vcs_diff / vcs_patch, highlighting in the @pierre/diffs worker pool).
// A small diff opens first so the lazy panel chunk and the worker pool are warm, as in a running app; then the big one.
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { HostClient } from '../../../../host/client'
import { HostProvider } from '../../../../host/HostProvider'
import { memoryStorage } from '../../../../host/outbox'
import type { ConnectionState, Transport } from '../../../../host/transport'
import type { ClientFrame, DiffFileStat, HostFrame, ThreadCard } from '../../../../host/wire'
import { V1Boundary } from '../../V1Boundary'
import { V1ChangesSurface } from '../changes/V1ChangesSurface'
import { collectGarbage, frames, longTaskRecorder, startProfile } from './mainThreadProbe'

vi.setConfig({ testTimeout: 120_000, expect: { poll: { timeout: 60_000, interval: 10 } } })

const FROM = '1'.repeat(40)
const TO = '2'.repeat(40)

/** A modified TypeScript file: one hunk of 2,500 removed and 2,500 added lines, interleaved as a rewrite reads. */
export function bigPatch(path: string, pairs: number): string {
  const out = ['diff --git a/' + path + ' b/' + path, '--- a/' + path, '+++ b/' + path, '@@ -1,' + pairs + ' +1,' + pairs + ' @@']
  for (let i = 0; i < pairs; i++) {
    out.push('-export function handler' + i + '(req: Request): Response { return render(req, "old-' + i + '", { cache: ' + (i % 3) + ' }) }')
    out.push('+export async function handler' + i + '(req: Request): Promise<Response> { return await render(req, "new-' + i + '", { cache: ' + (i % 5) + ' }) }')
  }
  return out.join('\n') + '\n'
}

function smallPatch(path: string) {
  return 'diff --git a/' + path + ' b/' + path + '\n--- a/' + path + '\n+++ b/' + path + '\n@@ -1,2 +1,2 @@\n-const a = 1;\n+const a = 2;\n const c = 4;\n'
}

class VcsHost implements Transport {
  private readonly files: DiffFileStat[];
  private readonly patch: (path: string) => string;
  private readonly card: ThreadCard;
  state: ConnectionState = 'open'
  constructor(files: DiffFileStat[], patch: (path: string) => string, card: ThreadCard) {
    this.files = files;
    this.patch = patch;
    this.card = card;
  }
  private cbs = new Set<(frame: HostFrame) => void>()
  send(frame: ClientFrame) {
    queueMicrotask(() => {
      if (frame.type === 'subscribe_cards') this.emit({ type: 'cards_snapshot', subId: frame.subId, cursor: 1, cards: [this.card] } as HostFrame)
      else if (frame.type === 'vcs_diff') {
        const additions = this.files.reduce((n, f) => n + f.additions, 0)
        const deletions = this.files.reduce((n, f) => n + f.deletions, 0)
        this.emit({ type: 'vcs_diff', reqId: frame.reqId, threadId: frame.threadId, diff: {
          scope: frame.scope, state: 'ready', runId: 'run-1', turn: 1, from: FROM, to: TO, files: this.files,
          ...(frame.scope === 'branch' ? { baseRef: 'origin/main', headRef: 'feature' } : {}),
          totals: { count: this.files.length, additions, deletions },
          turns: [{ turn: 1, runId: 'run-1', status: 'ready', capturedAt: '2026-12-04T00:00:00Z' }],
        } })
      } else if (frame.type === 'vcs_patch') {
        this.emit({ type: 'vcs_patch', reqId: frame.reqId, threadId: frame.threadId, patch: { patch: frame.paths.map((p) => this.patch(p)).join(''), truncated: false } })
      }
    })
  }
  private emit(frame: HostFrame) { for (const cb of this.cbs) cb(frame) }
  onFrame(cb: (frame: HostFrame) => void) { this.cbs.add(cb); return () => this.cbs.delete(cb) }
  onState() { return () => {} }
  close() {}
}

function card(id: string): ThreadCard {
  return {
    id, kind: 'worker', title: 'Diff', projectId: null, botId: null, parent: null, engine: { provider: 'codex', model: 'gpt-5' },
    engineRef: null, status: 'idle', needsYou: null, latestAnswerExcerpt: '', children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: 'steer', archivedAt: null, updatedAt: '2026-12-04T00:00:00Z', epoch: 1, appliedSeq: 1, cardSeq: 1,
  } as ThreadCard
}

const mounted: Array<() => void> = []
afterEach(() => { for (const m of mounted.splice(0)) m() })

function mount(threadId: string, files: DiffFileStat[], patch: (path: string) => string): { row: HTMLDivElement; root: Root } {
  const c = card(threadId)
  const client = new HostClient(new VcsHost(files, patch, c), {
    outbox: memoryStorage(), cache: { load: () => ({ cards: { [threadId]: c }, bots: {}, lines: {} }), save: () => {} }, demo: null,
  })
  const row = document.createElement('div')
  row.style.cssText = 'display:flex;flex-direction:column;width:1100px;height:800px'
  document.body.prepend(row)
  const root = createRoot(row)
  mounted.push(() => { root.unmount(); row.remove(); client.close() })
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1Boundary style={{ display: 'flex', flexDirection: 'column', flex: '1 1 0%', minHeight: 0 }}>
        <V1ChangesSurface threadId={threadId} cwd="/work/repo" visible />
      </V1Boundary>
    </HostProvider>,
  )
  return { row, root }
}

// Code lines, without the shadow root's style text.
const shown = (row: HTMLElement) => [...row.querySelectorAll('diffs-container')]
  .flatMap((c) => [...(c.shadowRoot?.querySelectorAll('[data-line]') ?? [])].map((l) => l.textContent ?? '')).join('|')
const header = (row: HTMLElement) => row.querySelector('diffs-container')?.shadowRoot?.querySelector<HTMLElement>('[data-diffs-header]') ?? null

/** Files open collapsed (v1 diffFilesCollapsed defaults to true): opening one is a click on its header. */
async function expand(row: HTMLElement, line: string) {
  await expect.poll(() => header(row)).not.toBeNull()
  header(row)!.click()
  await expect.poll(() => shown(row)).toContain(line)
}

it('counts main-thread long tasks while the Changes tab loads and opens a 5,000-line diff', async () => {
  const warm = mount('t-warm', [{ path: 'src/small.ts', previousPath: null, changeType: 'change', additions: 1, deletions: 1 }], smallPatch)
  await expand(warm.row, 'const a = 2')
  for (const m of mounted.splice(0)) m()
  await frames(10)
  await collectGarbage()

  const PAIRS = 2500
  // Load: the list, the patch read and its parse, until the file's header shows.
  let tasks = longTaskRecorder()
  let profile = await startProfile()
  let started = performance.now()
  const big = mount('t-big', [{ path: 'src/big.ts', previousPath: null, changeType: 'change', additions: PAIRS, deletions: PAIRS }], (p) => bigPatch(p, PAIRS))
  await expect.poll(() => header(big.row)?.textContent ?? '').toContain('src/big.ts')
  await frames(5)
  const loadMs = performance.now() - started
  const load = { ms: Math.round(loadMs), longTasks: tasks.stop().summary, profileSelfMs: await profile.stop() }

  // Open: a click on the header until code lines show, then 1 s for the worker pool's highlighting to land (the gate's
  // window), then 3 s more for the profile.
  tasks = longTaskRecorder()
  profile = await startProfile()
  started = performance.now()
  await expand(big.row, 'handler0(req')
  const firstLinesMs = performance.now() - started
  await new Promise((r) => setTimeout(r, 1000))
  const openTasks = tasks.stop()
  await new Promise((r) => setTimeout(r, 3000))
  await frames(5)
  const open = { firstLinesMs: Math.round(firstLinesMs), longTasks: openTasks.summary, durations: openTasks.durations.map(Math.round), profileSelfMs: await profile.stop() }
  console.log('DIFF ' + JSON.stringify({ lines: PAIRS * 2, load, open }))
  expect(shown(big.row)).toContain('handler0(req')
  // Opening the file paints from the parsed patch and highlights in the worker pool (v1 DiffWorkerPoolProvider):
  // goat2 73f75dcf8f measured 0 long tasks here. A main-thread highlight of 5,000 lines would take far longer.
  expect(open.longTasks.maxMs).toBeLessThan(250)
})

