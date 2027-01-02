import { describe, expect, it } from 'vitest'
import { blankCard, item, line } from '../host/fakeHost.ts'
import { apply, emptyState, emptyThread } from '../host/store.ts'
import type { NativeAgentRecord, RecoveredNativeSnapshot } from './model.ts'
import { graphRows, workerTree, type Row } from './workerTree.ts'
import { projectAgents } from './project.ts'

const at = '2026-11-30T00:00:00Z'
const record = (patch: Partial<NativeAgentRecord> = {}): NativeAgentRecord => ({ epoch: 'e', nativeKey: 'n', itemId: 'i', runId: 'r', driver: 'd', subagentId: 's', childThreadId: null, status: 'running', title: null, task: 'task', provider: 'p', model: null, firstSeq: 1, lastSeq: 1, firstAt: 1, lastAt: 1, ...patch })
const snapshot = (entries: NativeAgentRecord[], epoch = 'e', complete = true, truncatedCount = 0): RecoveredNativeSnapshot => ({ epoch, entries: new Map(entries.map((entry, index) => [String(index), entry])), complete, truncatedCount })
const state = () => ({ ...emptyState(), cardsCaughtUp: true, threads: { p: { ...emptyThread('p', 'sub'), caughtUp: true, cursor: { epoch: 'e', seq: 10 } } } })
const project = (s: ReturnType<typeof state>, recoveredNative: RecoveredNativeSnapshot, running?: { epoch: string; items: Record<string, ReturnType<typeof item>> }) => projectAgents({ state: s, parentThreadId: 'p', recoveredNative, ...(running ? { running } : {}) })

describe('projectAgents', () => {
  it('keeps children under a native spawn through a live wait and its completion', () => {
    const root = { ...blankCard('p', 'user', 'Root', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', activeRunId: 'r' }
    const s = { ...state(), cards: { p: root } }
    const spawn = item('p', 'r', 'spawn', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's',
      providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: null })
    const wait = { ...spawn, id: 'wait', ordinal: 2 }
    const done = (seq: number, value: typeof spawn) => line(seq, at, { type: 'item.completed', runId: 'r', engineLocator: null, item: value })
    const child = { ...spawn, subagentId: 'child', id: 'c', parentItemId: 'spawn' }
    s.threads.p.lines.push(done(1, spawn), done(2, child))
    const tree = (running?: Parameters<typeof project>[2]) => workerTree(root, s.cards, project(s, snapshot([]), running).entries, null)
    expect(tree({ epoch: 'e', items: { wait: { ...wait, status: 'running' } } }).children).toMatchObject([
      { agent: { itemId: 'wait', lifecycle: 'running' }, children: [{ agent: { subagentId: 'child' } }] },
    ])
    s.threads.p.lines.push(done(3, wait))
    expect(tree().children).toMatchObject([{ agent: { itemId: 'wait', lifecycle: 'done' }, children: [{ agent: { subagentId: 'child' } }] }])
  })
  it('only resolves a unique item owner in the same driver, run and machine', () => {
    const root = blankCard('p', 'user', 'Root', at, { botId: null, parent: null, model: 'm', cwd: '/' })
    const child = record({ subagentId: 'child', itemId: 'c', parentItemId: 'spawn' })
    const parent = record({ firstItemId: 'spawn', itemId: 'wait', lastSeq: 3 })
    const entries = (...parents: NativeAgentRecord[]) => project(state(), snapshot([child, ...parents])).entries
    const nested = (list: ReturnType<typeof entries>) => workerTree(root, { p: root }, list, null).children
      .filter(node => node.children.length).map(node => node.agent?.subagentId)
    const reused = record({ subagentId: 'second', itemId: 'spawn' })
    expect(nested(entries(parent, { ...reused, driver: 'other' }, { ...reused, runId: 'other' }))).toEqual(['s'])
    expect(nested(entries(parent, reused))).toEqual([])
    expect(nested(entries(reused, parent))).toEqual([])
    expect(nested(entries({ ...parent, runId: 'old' }, record({ itemId: 'new', lastSeq: 4 })))).toEqual([])
    expect(nested(entries(parent).map(e => e.subagentId === 's' ? { ...e, parentThreadId: ':remote:["peer","p"]' } : e))).toEqual([])
  })
  it('nests historical subagents by item within a run and retains orphaned and cyclic workers', () => {
    const root = blankCard('p', 'user', 'Root', at, { botId: null, parent: null, model: 'm', cwd: '/' })
    const projection = project(state(), snapshot([
      record({ subagentId: 'child', itemId: 'c', parentItemId: 'i', status: 'completed' }),
      record({ subagentId: 'other', runId: 'other', itemId: 'o', parentItemId: 'i' }),
      record({ subagentId: 'self', itemId: 'x', parentItemId: 'x' }),
      record(),
    ]))
    const tree = workerTree(root, { p: root }, projection.entries, null)
    expect(tree.children.map(node => node.agent?.subagentId)).toEqual(['other', 'self', 's'])
    expect(tree.children[2]?.children[0]?.agent).toMatchObject({ subagentId: 'child', lifecycle: 'done' })
  })
  it('draws active workers under their real parent at any depth and counts only the active ones', () => {
    const lidge = { nodeId: 'lidge', name: 'lidge' }
    const launchedBy = (threadId: string, via: 'thread_launch' | 'delegate_task') =>
      ({ kind: 'launch' as const, via, threadId, threadTitle: threadId, environmentId: 'goat2-local', environmentLabel: null })
    const card = (id: string, parent: string | null, extra: object = {}) => ({ ...blankCard(id, 'worker', id, at, { botId: null, parent: parent ? { threadId: parent, byItemId: id } : null, model: 'm', cwd: '/' }), ...extra })
    const run = { status: 'running' as const, activeRunId: 'r' }, done = { latestRunOutcome: 'completed' as const }
    const root = card('p', null)
    const cards = (live: object) => Object.fromEntries([
      root,
      card('waiting', null, { ...done, launchedBy: launchedBy('p', 'thread_launch') }),
      card('remote', null, { ...live, machine: lidge, launchedBy: launchedBy('waiting', 'delegate_task') }),
      card('finished', 'waiting', done),
      card('deep', 'finished', live),
      card('failed', null, { latestRunOutcome: 'failed', launchedBy: launchedBy('p', 'thread_launch') }),
      card('nested', null, { ...live, launchedBy: launchedBy('failed', 'thread_launch') }),
      card('quiet', null, { ...done, launchedBy: launchedBy('p', 'thread_launch') }),
      card('stray', null, { ...live, launchedBy: launchedBy('unheld', 'delegate_task') }),
    ].map(c => [c.id, c]))
    const outline = (rows: readonly Row[]): unknown[] => rows.map(({ node, status, context, children }) =>
      [node.card?.id ?? node.agent?.subagentId ?? 'missing', status, ...(context ? ['context'] : []), ...(children.length ? [outline(children)] : [])])
    const agents = (status: string) => projectAgents({ state: { ...state(), cards: {} }, parentThreadId: 'p',
      recoveredNative: snapshot([record({ subagentId: 'native', parentTaskId: 'evicted', status })]) }).entries

    const graph = graphRows(workerTree(root, cards(run), agents('running'), null))
    const waiting = ['waiting', 'waiting', 'context', [
      ['remote', 'running'], ['finished', 'waiting', 'context', [['deep', 'running']]],
    ]]
    const missing = ['missing', 'unavailable', 'context', [['native', 'running']]]
    expect(outline(graph.active)).toEqual([waiting, ['failed', 'failed', 'context', [['nested', 'running']]], missing])
    expect(outline(graph.subs)).toEqual([waiting, missing])
    expect(graph).toMatchObject({ launched: 1, liveDetails: { length: 3 }, history: { length: 8 } })

    const settled = graphRows(workerTree(root, cards(done), agents('completed'), null))
    expect(settled).toMatchObject({ active: [], subs: [], launched: 0, liveDetails: [], history: { length: 8 } })
  })
  it('keeps the delegated task when a later round re-registers the child (GOAT 1 subagent prompt), timing from the current round', () => {
    // The host records child.started again for each thread.send and each message typed into the child (goat2-host-core
    // mcp_ops.rs thread.send, actor.rs human follow-up), with that message as its task (owner bug 2026-12-05: "ㄱㄱ").
    const child = blankCard('child', 'worker', '[lane] audit', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const s = state()
    const view = { ...s.threads.p, lines: [
      { v: 1, seq: 1, at: '2026-11-30T00:00:00Z', type: 'child.started', childThreadId: 'child', task: 'Audit the Agents tab against GOAT 1.', byItemId: 'i' },
      { v: 1, seq: 2, at: '2026-11-30T01:00:00Z', type: 'child.started', childThreadId: 'child', task: 'ㄱㄱ', byItemId: 'human:child:in-2' },
    ] } as unknown as typeof s.threads.p
    const result = project({ ...s, threads: { p: view }, cards: { child } }, snapshot([]))
    expect(result.entries[0]).toMatchObject({ task: 'Audit the Agents tab against GOAT 1.', createdAt: Date.parse('2026-11-30T01:00:00Z') })
  })
  it('selects children of a remote parent only from that parent machine', () => {
    const base = blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const remote = { ...base, machine: { nodeId: 'peer-a', name: 'Peer A' } }
    const other = { ...base, machine: { nodeId: 'peer-b', name: 'Peer B' } }
    const parentKey = `:remote:${JSON.stringify(['peer-a', 'p'])}`
    const view = { ...emptyThread(parentKey, 'sub'), caughtUp: true, cursor: { epoch: 'e', seq: 10 } }
    const result = projectAgents({ state: { ...emptyState(), cardsCaughtUp: true, threads: { [parentKey]: view }, cards: { child: base, a: remote, b: other } }, parentThreadId: parentKey, recoveredNative: snapshot([]) })
    expect(result.entries.map(entry => entry.viewThreadId)).toEqual([`:remote:${JSON.stringify(['peer-a', 'child'])}`])
  })
  it('matches creating and loaded intermediate items and clears resolved requests', () => {
    const s = state()
    const intermediate = item('p', 'r', 'middle', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: null })
    s.threads.p.lines.push({ v: 1, seq: 2, at, type: 'item.completed', runId: 'r', engineLocator: null, item: intermediate })
    s.threads.p.lines.push({ v: 1, seq: 3, at, type: 'request.opened', requestId: 'q', runId: 'r', itemId: 'middle', kind: 'approval', summary: 'Review' })
    const records = snapshot([record({ itemId: 'latest', firstItemId: 'first', lastSeq: 9 })])
    expect(project(s, records).counts.needsYou).toBe(1)
    s.threads.p.lines.push({ v: 1, seq: 4, at, type: 'request.resolved', requestId: 'q', outcome: 'accept' })
    expect(project({ ...s, threads: { p: { ...s.threads.p, lines: [...s.threads.p.lines] } } }, records).counts.needsYou).toBe(0)
    const first = state()
    first.threads.p.lines.push({ v: 1, seq: 1, at, type: 'request.opened', requestId: 'q', runId: 'r', itemId: 'first', kind: 'approval', summary: 'Review' })
    expect(project(first, records).counts.needsYou).toBe(1)
    expect(project(first, snapshot([record({ itemId: '' })])).counts.needsYou).toBe(0)
    const other = record({ itemId: 'first', subagentId: 'other' })
    const shared = record({ itemId: 'latest', firstItemId: 'first', itemAliases: [] })
    for (const order of [[shared, other], [other, shared]])
      expect(project(first, snapshot(order)).entries.filter(e => e.needsYou).map(e => e.subagentId)).toEqual(['other'])
  })
  it('takes the real run times from the loaded item over the snapshot log times (no "Completed 1ms")', () => {
    // The native summary's firstAt/lastAt are when the fold logged the agent (1 ms apart); the same item's
    // startedAt/updatedAt say it ran 03:48:54Z -> 03:49:44Z.
    const logged = Date.parse('2026-12-01T03:49:44.000Z')
    const s = state()
    const done = { ...item('p', 'r', 'i', '2026-12-01T03:49:44.000Z', { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: 'ok' }), status: 'completed' as const, startedAt: '2026-12-01T03:48:54.000Z' }
    s.threads.p.lines.push({ v: 1, seq: 2, at, type: 'item.completed', runId: 'r', engineLocator: null, item: done })
    const entry = project(s, snapshot([record({ nativeKey: JSON.stringify(['d', 's']), status: 'completed', lastSeq: 2, firstAt: logged - 1, lastAt: logged })])).entries[0]!
    expect(entry.updatedAt! - entry.createdAt!).toBe(50_000)
  })
  it('shows no duration for a finished agent whose run time is unknown', () => {
    // Start equal to end (one event carried both) or no start: unknown, never a fake "1ms".
    expect(project(state(), snapshot([record({ status: 'completed', firstAt: 5, lastAt: 5 })])).entries[0]?.createdAt).toBeNull()
    expect(project(state(), snapshot([record({ status: 'completed', firstAt: 0, lastAt: 5 })])).entries[0]?.createdAt).toBeNull()
    expect(project(state(), snapshot([record({ status: 'completed', firstAt: 1, lastAt: 5 })])).entries[0]?.createdAt).toBe(1)
    expect(project(state(), snapshot([record({ status: 'running', firstAt: 5, lastAt: 5 })])).entries[0]?.createdAt).toBe(5)
  })
  it('selects latest native sequence and terminal on an exact tie', () => {
    const result = project(state(), snapshot([record({ lastSeq: 3, status: 'failed' }), record({ lastSeq: 2, status: 'running' })]))
    expect(result.entries[0]?.lifecycle).toBe('failed')
    expect(project(state(), snapshot([record(), record({ itemId: 'other', status: 'completed' })])).entries[0]?.lifecycle).toBe('done')
  })
  it('enriches missing metadata only for the same native event while retaining its state', () => {
    const old = record({ status: 'completed', task: null, provider: null, title: 'kept', ordinal: null })
    const loaded = record({ status: 'running', task: 'recovered', provider: 'provider', title: 'replacement', model: 'model', summary: 'summary', ordinal: 0 })
    const result = project(state(), snapshot([old, loaded]))
    expect(result.entries[0]).toMatchObject({ lifecycle: 'done', task: 'recovered', providerInstanceId: 'provider', title: 'kept', model: 'model', summary: 'summary' })
    const current = { ...state(), cards: { p: { ...blankCard('p', 'user', 'Parent', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', activeRunId: 'r' } } }
    const live = { ...item('p', 'r', 'next', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'live', result: null, ordinal: 1 }), status: 'running' as const }
    expect(project(current, snapshot([old, loaded]), { epoch: 'e', items: { next: live } }).entries[0]?.itemId).toBe('next')
  })
  it('does not enrich from a different item, run, sequence, native key, or epoch', () => {
    const old = record({ status: 'completed', task: null, lastSeq: 5 })
    for (const patch of [{ itemId: 'other' }, { runId: 'other' }, { lastSeq: 4 }, { nativeKey: 'other' }, { epoch: 'old' }]) {
      const other = record({ ...patch, status: 'running', task: 'wrong', lastAt: 0, lastSeq: patch.lastSeq ?? 5 })
      expect(project(state(), snapshot([old, other])).entries[0]?.task).toBeNull()
    }
  })
  it('rejects old epoch recovery and marks it incomplete', () => {
    const result = project(state(), snapshot([record({ epoch: 'old' })], 'old'))
    expect(result.entries).toEqual([])
    expect(result.complete).toBe(false)
    expect(result.entries.filter((entry) => entry.lifecycle === 'running')).toEqual([])
  })
  it('atomically replaces native child with its archived card', () => {
    const s = state()
    const native = record({ childThreadId: 'child' })
    expect(project(s, snapshot([native])).counts.total).toBe(1)
    const card = { ...blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' }), archivedAt: at, status: 'needs_you' as const }
    const result = project({ ...s, cards: { child: card } }, snapshot([native]))
    expect(result.entries.map(e => e.key)).toEqual(['thread:child'])
    expect(result.counts).toMatchObject({ total: 1, needsYou: 0, running: 0 })
  })
  it('does not let stale running replace completed native state', () => {
    const live = item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: null })
    const result = project(state(), snapshot([record({ status: 'completed' })]), { epoch: 'e', items: { i: live } })
    expect(result.entries[0]?.lifecycle).toBe('done')
  })
  it('accepts newer items in the current run after a native identity is reused', () => {
    const s = state()
    s.threads.p.lines.push({ v: 1, seq: 2, at, type: 'request.opened', requestId: 'q', runId: 'old-run', itemId: 'first', kind: 'approval', summary: 'Review' })
    const parent = { ...blankCard('p', 'user', 'Parent', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', activeRunId: 'new-run' }
    const current = { ...s, cards: { p: parent } }
    const old = snapshot([record({ itemId: 'old-item', firstItemId: 'first', runId: 'old-run', status: 'completed', lastAt: Date.parse(at) })])
    const live = { ...item('p', 'new-run', 'new-item', '2026-11-30T00:00:01Z', { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'new', result: null }), status: 'running' as const }
    const next = { ...live, id: 'next-item', ordinal: 2, updatedAt: '2026-11-30T00:00:02Z' }
    const open = line(1, at, { type: 'request.opened', requestId: 'q', runId: 'new-run', itemId: live.id, kind: 'approval', summary: 'Review' })
    const pending = { ...current, threads: { p: { ...s.threads.p, lines: [open] } } }
    expect(project(pending, snapshot([]), { epoch: 'e', items: { live, next } }).entries)
      .toMatchObject([{ itemId: 'next-item', itemAliases: ['new-item'], needsYou: true }])
    const result = project(current, old, { epoch: 'e', items: { live, next } })
    expect(result.entries[0]).toMatchObject({ lifecycle: 'running', itemId: 'next-item', runId: 'new-run', needsYou: true })
    expect(result.counts).toMatchObject({ running: 1, done: 0 })
    expect(project(current, old, { epoch: 'e', items: { live: { ...live, runId: 'stale' } } }).entries[0]).toMatchObject({ lifecycle: 'done', itemId: 'old-item' })
    expect(project(current, old, { epoch: 'e', items: { live: { ...live, id: 'old-item', runId: 'old-run', updatedAt: at } } }).entries[0]).toMatchObject({ lifecycle: 'done', itemId: 'old-item' })
    expect(project(current, old, { epoch: 'e', items: { live: { ...live, id: 'old-item' } } }).entries[0]).toMatchObject({ lifecycle: 'done', itemId: 'old-item' })
    for (const updatedAt of [at, '2020-01-01T00:00:00Z']) {
      expect(project(current, old, { epoch: 'e', items: { live: { ...live, updatedAt } } }).entries[0]).toMatchObject({ lifecycle: 'running', itemId: 'new-item', runId: 'new-run' })
    }
    const sameRun = snapshot([record({ itemId: 'later', runId: 'new-run', ordinal: 4 })])
    expect(project(current, sameRun, { epoch: 'e', items: { live: { ...live, ordinal: 3 } } }).entries[0]).toMatchObject({ itemId: 'later', runId: 'new-run' })
    expect(project(current, sameRun, { epoch: 'e', items: { live: { ...live, ordinal: 5, updatedAt: at } } }).entries[0]).toMatchObject({ itemId: 'new-item', runId: 'new-run' })
    expect(project(current, snapshot([record({ itemId: 'later', runId: 'new-run' })]), { epoch: 'e', items: { live } }).entries[0]).toMatchObject({ itemId: 'later', runId: 'new-run' })
    const completedWithoutOrdinal = snapshot([record({ itemId: 'later', runId: 'new-run', status: 'completed', lastAt: Date.parse('2026-11-30T00:00:10Z') })])
    expect(project(current, completedWithoutOrdinal, { epoch: 'e', items: { live: { ...live, ordinal: 1 } } }).entries[0]).toMatchObject({ lifecycle: 'done', itemId: 'later' })
    const oldRunning = snapshot([record({ itemId: 'old-item', runId: 'old-run', status: 'running', lastAt: Date.parse(at) })])
    expect(project(current, oldRunning, { epoch: 'e', items: { live } }).entries[0]).toMatchObject({ lifecycle: 'running', itemId: 'new-item', runId: 'new-run' })
    expect(project(current, oldRunning, { epoch: 'e', items: { live: { ...live, runId: 'stale' } } }).entries[0]).toMatchObject({ lifecycle: 'running', itemId: 'old-item', runId: 'old-run' })
  })
  it('keeps the newest call and its running details while a reused task is ending', () => {
    const s = state()
    const later = '2026-11-30T00:00:02Z'
    const prior = { driver: 'codex', taskId: 's', kind: 'subagent', status: 'running', runId: 'old', itemId: 'i', startedAt: at, updatedAt: at } as const
    const current = { ...prior, runId: 'r', startedAt: later, updatedAt: later, progress: 'working' }
    const running = item('p', 'r', 'i', later, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 's',
      providerInstanceId: 'p', childThreadId: null, prompt: 'current', model: 'm', parentItemId: 'parent', status: 'running', result: null })
    s.threads.p.endingWork = [prior]
    for (const items of [[], [current], [current, { ...prior, runId: 'r', itemId: 'earlier' }]]) {
      s.threads.p.liveWork = { revision: 1, total: items.length, items }
      expect(project(s, snapshot([]), { epoch: 'e', items: { i: running } }).entries).toMatchObject([
        { runId: 'r', itemId: 'i', task: 'current', model: 'm', parentItemId: 'parent', canStop: true, summary: items.length ? 'working' : null },
      ])
    }
  })
  it('prefers newer completed log entries over recovered records', () => {
    const s = state()
    const finished = { ...item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: 'done' }), status: 'completed' as const }
    s.threads.p.lines.push({ v: 1, seq: 5, at, type: 'item.completed', runId: 'r', engineLocator: null, item: finished })
    const result = project(s, snapshot([record({ lastSeq: 2 })]))
    expect(result.entries[0]).toMatchObject({ lifecycle: 'done', summary: 'done' })
  })
  it('retains all recovered agents and reports incomplete recovery', () => {
    const records = Array.from({ length: 300 }, (_, i) => record({ subagentId: String(i) }))
    const result = project(state(), snapshot(records, 'e', false))
    expect(result.counts).toMatchObject({ total: 300, running: 300 })
    expect(result.complete).toBe(false)
    expect(result.nativeAgentsTruncated).toBe(false)
    expect(result.entries.filter((entry) => entry.lifecycle === 'running')).toHaveLength(300)
  })
  it('counts a running native agent with an open related request in both categories', () => {
    const s = state()
    s.threads.p.lines.push({ v: 1, seq: 1, at, type: 'request.opened', requestId: 'request', runId: 'r', itemId: 'i', kind: 'approval', summary: 'Review' })
    const result = project(s, snapshot([record()]))
    expect(result.counts).toMatchObject({ total: 1, running: 1, needsYou: 1 })
  })
  it('does not count a usage limit on an old card as attention', () => {
    const s = state()
    const card = { ...blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' }), status: 'needs_you' as const, needsYou: { kind: 'usage_limit', summary: 'limit' } }
    expect(project({ ...s, cards: { child: card } }, snapshot([])).counts.needsYou).toBe(0)
  })
  it('only merges current live updates for the same item and run', () => {
    const live = { ...item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'new', progress: 'working', result: null }), status: 'running' as const }
    const base = snapshot([record({ task: 'old', lastSeq: 99 })])
    const run = (i: typeof live, epoch = 'e') => project(state(), base, { epoch, items: { i } }).entries[0]
    expect(run(live)).toMatchObject({ key: 'native:p:d:s', task: 'new', summary: 'working', lifecycle: 'running' })
    expect(run({ ...live, id: 'other' })?.task).toBe('old')
    expect(run({ ...live, runId: 'other' })?.task).toBe('old')
    expect(run(live, 'old')?.task).toBe('old')
    expect(run({ ...live, updatedAt: '1970-01-01T00:00:00.000Z' })?.task).toBe('old')
    expect(project(state(), snapshot([record({ status: 'interrupted' })]), { epoch: 'e', items: { i: live } }).entries[0]?.lifecycle).toBe('interrupted')
    expect(project(state(), snapshot([]), { epoch: 'old', items: { i: live } }).counts.total).toBe(0)
    expect(project(state(), snapshot([]), { epoch: 'e', items: { i: live } }).counts.running).toBe(1)
  })
  it('derives app lifecycle from card outcomes and suppresses archived activity', () => {
    const s = state()
    const base = blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const get = (patch: Partial<typeof base>) => project({ ...s, cards: { child: { ...base, ...patch } } }, snapshot([])).entries[0]!
    expect(get({ status: 'idle' }).lifecycle).toBe('unknown')
    expect(get({ status: 'queued' }).lifecycle).toBe('queued')
    expect(get({ status: 'idle', latestRunOutcome: 'completed' }).lifecycle).toBe('done')
    expect(get({ status: 'idle', latestRunOutcome: 'failed' }).lifecycle).toBe('failed')
    expect(get({ status: 'idle', latestRunOutcome: 'stopped_by_person' }).lifecycle).toBe('interrupted')
    expect(get({ status: 'running', archivedAt: at, latestRunOutcome: 'failed', openAsks: 1 })).toMatchObject({ lifecycle: 'failed', needsYou: false, canStop: false })
    expect(get({ status: 'running', fenced: { at, reason: 'write_failed' } as never }).canStop).toBe(false)
  })
  it('uses a child report as fallback and resolves native requests', () => {
    const s = state()
    const card = blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    s.threads.p.lines.push({ v: 1, seq: 1, at, type: 'child.reported', childThreadId: 'child', childRunId: null, status: 'completed', summary: 'result', childCursor: { epoch: 'e', seq: 1 } })
    s.threads.p.lines.push({ v: 1, seq: 2, at, type: 'request.opened', requestId: 'q', runId: 'r', itemId: 'i', kind: 'approval', summary: 'Review' })
    s.threads.p.lines.push({ v: 1, seq: 3, at, type: 'request.resolved', requestId: 'q', outcome: 'accept' })
    const result = project({ ...s, cards: { child: card } }, snapshot([record()]))
    expect(result.entries.find(e => e.key === 'thread:child')).toMatchObject({ lifecycle: 'done', summary: 'result' })
    expect(result.counts.needsYou).toBe(0)
  })
  it('separates loading, completeness and truncation', () => {
    expect(projectAgents({ state: emptyState(), parentThreadId: 'p', recoveredNative: snapshot([]) })).toMatchObject({ loading: true, complete: false, nativeAgentsTruncated: false })
    expect(project({ ...state(), cardsCaughtUp: false }, snapshot([]))).toMatchObject({ loading: true, complete: false, nativeAgentsTruncated: false })
    expect(project(state(), snapshot([], 'e', true, 3))).toMatchObject({ loading: false, complete: false, nativeAgentsTruncated: true, nativeAgentsDropped: 3, counts: { total: 0 } })
    expect(project(state(), snapshot([], 'old', true, 3))).toMatchObject({ complete: false, nativeAgentsTruncated: false })
  })
  it('keeps loaded entries distinct from the total while recovering dropped agents', () => {
    const records = Array.from({ length: 300 }, (_, i) => record({ subagentId: String(i) }))
    const partial = project(state(), snapshot(records.slice(0, 256), 'e', false, 44))
    expect(partial).toMatchObject({ counts: { total: 256, running: 256 }, nativeAgentsDropped: 44, complete: false })
    expect(partial.entries.filter((entry) => entry.lifecycle === 'running')).toHaveLength(256)
    const recovered = project(state(), snapshot(records))
    expect(recovered).toMatchObject({ counts: { total: 300, running: 300 }, nativeAgentsDropped: 0, complete: true })
  })
  it('uses authoritative extended child counts without double counting child cards', () => {
    const s = state()
    const parent = { ...blankCard('p', 'user', 'Parent', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', children: { total: 4, running: 2, needsYou: 1, failed: 1, done: 1 } }
    const child = { ...blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' }), status: 'running' as const }
    const result = project({ ...s, cards: { p: parent, child } }, snapshot([record({ childThreadId: 'child' }), record({ subagentId: 'other' })], 'e', false, 2))
    expect(result.counts).toEqual({ total: 5, running: 3, needsYou: 1, failed: 1, done: 1 })
    expect(result.entries).toHaveLength(2)
  })
  it('requires all aggregate app children to be represented before completion', () => {
    const s = state()
    const parent = { ...blankCard('p', 'user', 'Parent', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', children: { total: 4, running: 2, needsYou: 0, failed: 0, done: 0 } }
    const child = blankCard('child', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const cards = { p: parent, child }
    expect(project({ ...s, cards }, snapshot([]))).toMatchObject({ complete: false, counts: { total: 4 }, entries: [expect.anything()] })
    expect(project({ ...s, cards: { ...cards, p: { ...parent, children: { ...parent.children, total: 1 } } } }, snapshot([]))).toMatchObject({ complete: true, counts: { total: 1 } })
    expect(project({ ...s, cards: { ...cards, p: { ...parent, children: { total: 4, running: 2 } } } }, snapshot([])).complete).toBe(false)
  })
  it('derives old-host counts from caught-up cards and keeps needs-you separate', () => {
    const s = state()
    const parent = { ...blankCard('p', 'user', 'Parent', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', children: { total: 20, running: 20 } }
    const base = blankCard('c', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const result = project({ ...s, cards: { p: parent, c: { ...base, status: 'needs_you', latestRunOutcome: 'completed' }, d: { ...base, id: 'd', status: 'needs_you' } } }, snapshot([]))
    expect(result.entries.map(e => e.lifecycle)).toEqual(['unknown', 'unknown'])
    expect(result.entries.every(e => !e.canStop)).toBe(true)
    expect(result.counts).toEqual({ total: 20, running: 20, needsYou: 2, failed: 0, done: 0 })
  })
  it('preserves command identifiers and refuses stops without an active app run', () => {
    const s = state()
    const base = blankCard('c', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const cards = { c: { ...base, status: 'running' as const, activeRunId: 'app-run' }, q: { ...base, id: 'q', status: 'queued' as const }, f: { ...base, id: 'f', activeRunId: 'fenced-run', fenced: { at, reason: 'write_failed' } as never } }
    const entries = project({ ...s, cards }, snapshot([record({ itemId: 'native-item', runId: 'native-run' }), record({ subagentId: 'missing', itemId: '', runId: null })])).entries
    expect(entries.map(({ itemId, runId, canStop }) => ({ itemId, runId, canStop }))).toEqual([
      { itemId: null, runId: 'app-run', canStop: true },
      { itemId: null, runId: null, canStop: false },
      { itemId: null, runId: 'fenced-run', canStop: false },
      { itemId: 'native-item', runId: 'native-run', canStop: true },
      { itemId: null, runId: null, canStop: false },
    ])
  })
  it('offers native stop only for nonterminal runs with an id', () => {
    const entries = project(state(), snapshot([record(), record({ subagentId: 'pending', status: 'pending' }), record({ subagentId: 'waiting', status: 'waiting' }), record({ subagentId: 'done', status: 'completed' }), record({ subagentId: 'missing', runId: null }), record({ subagentId: 'idle', status: 'idle' }), record({ subagentId: 'unknown', status: 'unknown' })])).entries
    expect(entries.map(e => e.canStop)).toEqual([true, true, true, false, false, false, false])
  })
  it('uses the active run rather than a previous outcome for needs-you children', () => {
    const s = state()
    const base = blankCard('c', 'worker', 'Child', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const cards = {
      c: { ...base, status: 'needs_you' as const, activeRunId: 'current', latestRunOutcome: 'completed' as const },
      d: { ...base, id: 'd', status: 'needs_you' as const, latestRunOutcome: 'completed' as const },
      e: { ...base, id: 'e', status: 'needs_you' as const, latestRunOutcome: 'failed' as const },
      f: { ...base, id: 'f', status: 'needs_you' as const, activeRunId: 'current', archivedAt: at, latestRunOutcome: 'failed' as const },
    }
    const result = project({ ...s, cards }, snapshot([]))
    expect(result.entries.map(({ lifecycle, needsYou }) => ({ lifecycle, needsYou }))).toEqual([
      { lifecycle: 'running', needsYou: true }, { lifecycle: 'unknown', needsYou: true },
      { lifecycle: 'unknown', needsYou: true }, { lifecycle: 'failed', needsYou: false },
    ])
  })
  it('accepts current same-item progress when recovered run identity is absent', () => {
    const live = { ...item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'new', result: null }), status: 'running' as const }
    expect(project(state(), snapshot([record({ runId: null, task: 'old' })]), { epoch: 'e', items: { i: live } }).entries[0]?.task).toBe('new')
    expect(project(state(), snapshot([record({ runId: 'other', task: 'old' })]), { epoch: 'e', items: { i: live } }).entries[0]?.task).toBe('old')
  })
  it('does not count an eviction again when its agent is loaded from history', () => {
    const s = state()
    const finished = { ...item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: 'done' }), status: 'completed' as const }
    s.threads.p.lines.push({ v: 1, seq: 5, at, type: 'item.completed', runId: 'r', engineLocator: null, item: finished })
    const result = project(s, snapshot([record({ lastSeq: 2 })], 'e', false, 1))
    expect(result).toMatchObject({ counts: { total: 1, done: 1 }, nativeAgentsDropped: 1, complete: false })
    expect(result.entries).toHaveLength(1)
  })
  it('fills driver on app_owned child cards from native records or providerInstanceId fallback', () => {
    const s = state()
    const base = blankCard('c1', 'worker', 'Child 1', at, { botId: null, parent: { threadId: 'p', byItemId: 'i' }, model: 'm', cwd: '/' })
    const withProvider = (id: string, providerInstanceId: string) => ({
      ...base,
      id,
      engine: { ...base.engine, providerInstanceId, modelSelection: { ...base.engine.modelSelection, instanceId: providerInstanceId } },
    })
    const c1 = withProvider('c1', 'codex')
    const c2 = withProvider('c2', 'claude-work')
    const c3 = withProvider('c3', 'custom-antigravity')
    const c4 = withProvider('c4', 'custom-cursor')
    const c5 = withProvider('c5', '')
    const completedSubagent = item('p', 'r', 'sub-item', at, {
      type: 'subagent', origin: 'provider_native', driver: 'cursor', subagentId: 's4', providerInstanceId: 'custom-cursor', childThreadId: 'c4', prompt: 'task', result: null,
    })
    s.threads.p.lines.push({ v: 1, seq: 2, at, type: 'item.completed', runId: 'r', engineLocator: null, item: completedSubagent })

    const result = projectAgents({
      state: { ...s, cards: { c1, c2, c3, c4, c5 } },
      parentThreadId: 'p',
      snapshotNative: snapshot([record({ driver: 'antigravity', subagentId: 's3', childThreadId: 'c3' })]),
      recoveredNative: snapshot([record({ driver: 'claudeAgent', subagentId: 's2', childThreadId: 'c2' })]),
    })
    const byKey = new Map(result.entries.map(e => [e.key, e.driver]))
    expect(byKey.get('thread:c1')).toBe('codex')
    expect(byKey.get('thread:c2')).toBe('claudeAgent')
    expect(byKey.get('thread:c3')).toBe('antigravity')
    expect(byKey.get('thread:c4')).toBe('cursor')
    expect(byKey.get('thread:c5')).toBeNull()

    const staleEpoch = projectAgents({
      state: { ...s, cards: { c2 } },
      parentThreadId: 'p',
      recoveredNative: snapshot([record({ epoch: 'old', driver: 'claudeAgent', subagentId: 's2', childThreadId: 'c2' })], 'old'),
    })
    expect(staleEpoch.entries[0]?.driver).toBe('claude-work')
  })

  it('includes remote task.create delegated workers with peer labels and accurate counts while excluding thread_launch', () => {
    const s = state()
    const parent = {
      ...blankCard('p', 'user', 'Coordinator', at, { botId: null, parent: null, model: 'm', cwd: '/' }),
      epoch: 'e',
      children: { total: 1, running: 0, needsYou: 0, failed: 0, done: 1 },
    }
    const localDone = {
      ...blankCard('local-1', 'worker', 'Local worker', at, { botId: null, parent: { threadId: 'p', byItemId: 'i-local' }, model: 'm', cwd: '/' }),
      status: 'idle' as const,
      latestRunOutcome: 'completed' as const,
    }
    const remoteRunning = {
      ...blankCard('remote-run', 'worker', 'Remote build', at, { botId: null, parent: null, model: 'm', cwd: '/' }),
      machine: { nodeId: 'peer-studio', name: 'Mac Studio' },
      launchedBy: {
        kind: 'launch' as const,
        threadId: 'p',
        environmentId: 'peer-a',
        environmentLabel: 'Origin Laptop',
        threadTitle: 'Coordinator',
        via: 'delegate_task' as const,
      },
      status: 'running' as const,
      activeRunId: 'run-remote-1',
    }
    const remoteFailedNeedsYou = {
      ...blankCard('remote-fail', 'worker', 'Remote lint', at, { botId: null, parent: null, model: 'm', cwd: '/' }),
      machine: { nodeId: 'peer-linux', name: '   ' },
      launchedBy: {
        kind: 'launch' as const,
        threadId: 'p',
        environmentId: 'peer-a',
        environmentLabel: 'Origin Laptop',
        threadTitle: 'Coordinator',
        via: 'delegate_task' as const,
      },
      status: 'failed' as const,
      latestRunOutcome: 'failed' as const,
      openAsks: 1,
    }
    const threadLaunched = {
      ...blankCard('launched-1', 'user', 'Launched lane', at, { botId: null, parent: null, model: 'm', cwd: '/' }),
      machine: { nodeId: 'peer-studio', name: 'Mac Studio' },
      launchedBy: {
        kind: 'launch' as const,
        threadId: 'p',
        environmentId: 'peer-a',
        environmentLabel: 'Origin Laptop',
        threadTitle: 'Coordinator',
        via: 'thread_launch' as const,
      },
      status: 'running' as const,
      activeRunId: 'run-launched',
    }
    const promoted = {
      ...blankCard('promoted-1', 'user', 'Promoted thread', at, { botId: null, parent: null, model: 'm', cwd: '/' }),
      launchedBy: {
        kind: 'promotion' as const,
        threadId: 'p',
        environmentId: 'peer-a',
        environmentLabel: null,
        threadTitle: 'Coordinator',
        via: 'delegate_task' as const,
      },
      status: 'idle' as const,
    }

    const result = project(
      {
        ...s,
        cards: {
          p: parent,
          'local-1': localDone,
          'remote-run': remoteRunning,
          'remote-fail': remoteFailedNeedsYou,
          'launched-1': threadLaunched,
          'promoted-1': promoted,
        },
      },
      snapshot([]),
    )

    const scoped = { ...s, cards: { p: parent, child: remoteRunning } }
    expect(projectAgents({ state: scoped, parentThreadId: 'p', localNodeId: 'other', recoveredNative: snapshot([]) }).entries).toEqual([])
    const remoteKey = `thread::remote:${JSON.stringify(['peer-studio', 'remote-run'])}`
    const failedKey = `thread::remote:${JSON.stringify(['peer-linux', 'remote-fail'])}`
    expect(result.entries.map(e => e.key)).toEqual(['thread:local-1', remoteKey, failedKey])
    expect(result.entries.find(e => e.key === 'thread:local-1')?.remotePeerLabel).toBeUndefined()
    expect(result.entries.find(e => e.key === remoteKey)).toMatchObject({
      lifecycle: 'running',
      remotePeerLabel: 'Mac Studio',
      viewThreadId: `:remote:${JSON.stringify(['peer-studio', 'remote-run'])}`,
      childThreadId: 'remote-run',
      canStop: true,
    })
    expect(result.entries.find(e => e.key === failedKey)).toMatchObject({
      lifecycle: 'failed',
      needsYou: true,
      remotePeerLabel: 'peer-linux',
    })
    expect(result.counts).toEqual({ total: 3, running: 1, needsYou: 1, failed: 1, done: 1 })
    expect(result.complete).toBe(true)
  })
})

describe('reopened native agents through the host store', () => {
  const first = '2026-11-30T00:00:01Z'
  const reopened = '2026-11-30T00:00:02Z'
  const last = '2026-11-30T00:00:03Z'
  const native = (updatedAt: string, status: 'running' | 'completed', result: string | null = null) => ({
    ...item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result }), status, updatedAt,
  })
  const setup = (idle: boolean) => {
    const parent = { ...blankCard('p', 'user', 'Parent', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', status: idle ? 'idle' as const : 'running' as const, ...(idle ? {} : { activeRunId: 'r' }), appliedSeq: 2 }
    let s: import('../host/store.ts').HostState = { ...state(), cardsSubId: 'cards', cards: { p: parent } }
    s = apply(s, { type: 'thread_event', subId: 'sub', threadId: 'p', line: { v: 1, seq: 1, at: first, type: 'item.completed', runId: 'r', engineLocator: null, item: native(first, 'completed', 'old') } }).state
    if (idle) s = apply(s, { type: 'thread_event', subId: 'sub', threadId: 'p', line: { v: 1, seq: 2, at: first, type: 'run.finished', runId: 'r', outcome: 'completed' } }).state
    return s
  }
  const start = (s: import('../host/store.ts').HostState, updatedAt: string) => apply(s, { type: 'item_started', subId: 'sub', threadId: 'p', item: native(updatedAt, 'running') }).state
  const view = (s: import('../host/store.ts').HostState) => projectAgents({ state: s, parentThreadId: 'p', recoveredNative: snapshot([]), running: { epoch: 'e', items: s.threads.p!.running } })
  it('shows a reopened item while its parent is active', () => {
    expect(view(start(setup(false), reopened))).toMatchObject({ entries: [{ lifecycle: 'running', summary: null }], counts: { running: 1, done: 0 } })
  })
  it('shows a reopened item after its parent is idle, including after an idle card update', () => {
    let s = start(setup(true), reopened)
    s = apply(s, { type: 'card_changed', subId: 'cards', card: { ...s.cards.p!, cardSeq: s.cards.p!.cardSeq + 1 } }).state
    expect(view(s)).toMatchObject({ entries: [{ lifecycle: 'running' }], counts: { running: 1, done: 0 } })
  })
  it('ignores the original stale start replay', () => {
    expect(view(start(setup(true), at))).toMatchObject({ entries: [{ lifecycle: 'done', summary: 'old' }], counts: { running: 0, done: 1 } })
  })
  it('shows the new result after the reopened item completes', () => {
    let s = start(setup(true), reopened)
    expect(view(s).counts.running).toBe(1)
    s = apply(s, { type: 'thread_event', subId: 'sub', threadId: 'p', line: { v: 1, seq: 3, at: last, type: 'item.completed', runId: 'r', engineLocator: null, item: native(last, 'completed', 'new') } }).state
    expect(view(s)).toMatchObject({ entries: [{ lifecycle: 'done', summary: 'new' }], counts: { running: 0, done: 1 } })
  })
  it('counts reopened and completed native agents correctly', () => {
    const before = view(setup(false)).counts
    const after = view(start(setup(false), reopened)).counts
    expect(before).toMatchObject({ total: 1, running: 0, done: 1 })
    expect(after).toMatchObject({ total: 1, running: 1, done: 0 })
  })
  it('preserves item.model on provider_native subagent items instead of dropping it to null', () => {
    const withModel = {
      ...native(last, 'completed', 'done'),
      model: 'gpt-5.4',
    }
    let s = setup(true)
    s = apply(s, {
      type: 'thread_event',
      subId: 'sub',
      threadId: 'p',
      line: { v: 1, seq: 3, at: last, type: 'item.completed', runId: 'r', engineLocator: null, item: withModel },
    }).state
    expect(view(s).entries[0]?.model).toBe('gpt-5.4')
  })

  it('preserves Web extended terminal precedence (interrupted_by_restart, stopped_by_person) and same-event early merge', () => {
    const s = state()
    const mk = (overrides: Partial<import('./model.ts').NativeAgentRecord>): import('./model.ts').NativeAgentRecord => ({
      epoch: 'e',
      nativeKey: JSON.stringify(['codex', 's-1']),
      itemId: 'item-1',
      runId: 'r-1',
      driver: 'codex',
      subagentId: 's-1',
      childThreadId: null,
      status: 'running',
      title: null,
      task: null,
      provider: 'codex',
      model: null,
      summary: null,
      firstSeq: 5,
      lastSeq: 5,
      firstAt: 1000,
      lastAt: 2000,
      ...overrides,
    })

    // Equal seq + equal lastAt: interrupted_by_restart and stopped_by_person win over running
    for (const termStatus of ['interrupted_by_restart', 'stopped_by_person'] as const) {
      const snap = snapshot([mk({ itemId: 'item-a', status: 'running' })])
      const rec = snapshot([mk({ itemId: 'item-b', status: termStatus })])
      const out = projectAgents({ state: s, parentThreadId: 'p', snapshotNative: snap, recoveredNative: rec })
      expect(out.entries[0]?.lifecycle).toBe('interrupted')
    }

    // Equal seq + equal lastAt: unknown status is non-terminal and does NOT beat running
    const unknownOut = projectAgents({
      state: s,
      parentThreadId: 'p',
      snapshotNative: snapshot([mk({ itemId: 'item-a', status: 'running', title: 'Kept' })]),
      recoveredNative: snapshot([mk({ itemId: 'item-b', status: 'future_status', title: 'Ignored' })]),
    })
    expect(unknownOut.entries[0]).toMatchObject({ lifecycle: 'running', title: 'Kept' })

    // Same-event early merge fills missing fields and keeps widest time span
    const mergedOut = projectAgents({
      state: s,
      parentThreadId: 'p',
      snapshotNative: snapshot([mk({ itemId: '', title: 'SnapTitle', firstAt: 1999, lastAt: 2000 })]),
      recoveredNative: snapshot([mk({ itemId: 'item-1', task: 'RecTask', firstAt: 1000, lastAt: 2005 })]),
    })
    expect(mergedOut.entries[0]).toMatchObject({
      itemId: 'item-1',
      title: 'SnapTitle',
      task: 'RecTask',
      createdAt: 1000,
      updatedAt: 2005,
    })
  })
})
