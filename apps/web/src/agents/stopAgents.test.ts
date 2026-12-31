import { describe, expect, it, vi } from 'vitest'
import type { AgentEntry } from './model'
import { createStopAgentsPort, StopAgentsController, stopTarget, type StopResult } from './stopAgents'
import { HostClient } from '../host/client.ts'
import { blankCard, FakeHost, line } from '../host/fakeHost.ts'
import { demoWorld } from '../host/demoWorld.ts'
import { memoryStorage } from '../host/outbox.ts'

function entry(i: number, patch: Partial<AgentEntry> = {}): AgentEntry {
  return { key: String(i), origin: 'app_owned', parentThreadId: 'parent', childThreadId: `child-${i}`,
    itemId: null, runId: `run-${i}`, driver: null, subagentId: null, title: null, task: null,
    providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false,
    createdAt: null, updatedAt: null, summary: null, canOpen: true, canStop: true, canOpenDetail: true, ...patch }
}

describe('stop agents port', () => {
  it('returns an outcome for each entry sharing a target', async () => {
    const port = vi.fn().mockResolvedValue([{ key: '1', status: 'unsupported' }])
    const controller = new StopAgentsController(port)
    expect(await controller.stop([entry(1), entry(2, { childThreadId: 'child-1', runId: 'run-1' })])).toEqual([
      { key: '1', status: 'unsupported' }, { key: '2', status: 'unsupported' },
    ])
    expect(port.mock.calls[0]![0]).toHaveLength(1)
  })
  it('maps targets with run fences and excludes unknown runs', () => {
    expect(stopTarget(entry(1))).toEqual({ kind: 'thread', threadId: 'child-1', expectedRunId: 'run-1' })
    expect(stopTarget(entry(2, { origin: 'provider_native', driver: 'd', subagentId: 's' }))).toEqual({ kind: 'native', driver: 'd', subagentId: 's', expectedRunId: 'run-2' })
    expect(stopTarget(entry(3, { runId: null }))).toBeNull()
  })
  it('waits for authoritative results for all 30 and suppresses concurrent duplicates', async () => {
    let resolve!: (value: StopResult[]) => void
    const port = vi.fn(() => new Promise<StopResult[]>(r => { resolve = r }))
    const controller = new StopAgentsController(port)
    const entries = Array.from({ length: 30 }, (_, i) => entry(i))
    let finished = false
    const result = controller.stop(entries).then(value => { finished = true; return value })
    expect(await controller.stop(entries)).toEqual([])
    expect(finished).toBe(false)
    resolve(entries.map(e => ({ key: e.key, status: 'stopped' })))
    expect(await result).toHaveLength(30)
    expect(port).toHaveBeenCalledOnce()
  })
  it('preserves mixed outcomes, missing results and permits retry', async () => {
    const port = vi.fn().mockResolvedValueOnce([{ key: '0', status: 'stopping' }, { key: '1', status: 'unsupported' }, { key: '2', status: 'failed' }]).mockResolvedValueOnce([{ key: '0', status: 'stopped' }])
    const controller = new StopAgentsController(port)
    expect((await controller.stop([entry(0), entry(1), entry(2), entry(3)])).map(r => r.status)).toEqual(['stopping', 'unsupported', 'failed', 'failed'])
    expect(await controller.stop([entry(0)])).toEqual([{ key: '0', status: 'stopped' }])
  })
  it('preserves not-running results and exposes port errors', async () => {
    const port = vi.fn().mockResolvedValueOnce([{ key: '0', status: 'not_running' }]).mockRejectedValueOnce(new Error('disconnected'))
    const controller = new StopAgentsController(port)
    expect(await controller.stop([entry(0)])).toEqual([{ key: '0', status: 'not_running' }])
    expect(await controller.stop([entry(0)])).toEqual([{ key: '0', status: 'failed', message: 'disconnected' }])
  })
})

describe('host adapter', () => {
  it('stops thirty supported children through the demo host', async () => {
    const world = demoWorld()
    const at = '2026-11-28T06:40:00.000Z'
    const requests = Array.from({ length: 30 }, (_, i) => {
      const id = `agent-${i}`, runId = `run-${i}`
      const card = { ...blankCard(id, 'worker', id, at, { botId: null, parent: { threadId: 't-reviewer', byItemId: 'item' }, model: 'm', cwd: '~' }), status: 'running' as const }
      world.threads[id] = { card, lines: [
        line(1, at, { type: 'thread.created', kind: card.kind, title: card.title, projectId: null, botId: null, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }),
        line(2, at, { type: 'run.started', runId, inputIds: [], generation: 1, engineRef: null }),
      ] }
      return { key: id, target: { kind: 'thread' as const, threadId: id, expectedRunId: runId } }
    })
    const host = new FakeHost(world, { runStepMs: 60_000 })
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: 'test' })
    await new Promise(resolve => setTimeout(resolve, 5))
    expect(await createStopAgentsPort(client, 't-reviewer')(requests)).toEqual(requests.map(r => ({ key: r.key, status: 'stopped' })))
    host.close()
  })
  it('uses the demo host and preserves unsupported and not_running outcomes on retry', async () => {
    const host = new FakeHost(demoWorld(), { runStepMs: 60_000 })
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: 'test' })
    await new Promise(resolve => setTimeout(resolve, 5))
    const port = createStopAgentsPort(client, 't-reviewer')
    const requests = [
      { key: 'child', target: { kind: 'thread' as const, threadId: 't-fix-empty', expectedRunId: 'run-f1' } },
      { key: 'native', target: { kind: 'native' as const, driver: 'claudeAgent', subagentId: 's', expectedRunId: 'r' } },
    ]
    expect(await port(requests)).toEqual([{ key: 'child', status: 'stopped' }, { key: 'native', status: 'unsupported' }])
    expect(await port(requests)).toEqual([{ key: 'child', status: 'not_running' }, { key: 'native', status: 'unsupported' }])
    host.close()
  })
  it('maps thirty results, preserves stopping and validates corruption and command failures', async () => {
    const host = new FakeHost(demoWorld())
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: 'test' })
    const command = vi.spyOn(client, 'command')
    const requests = Array.from({ length: 30 }, (_, i) => ({ key: `k${i}`, target: { kind: 'thread' as const, threadId: `t${i}`, expectedRunId: `r${i}` } }))
    const response = (results: unknown) => ({ type: 'command_result', reqId: 'x', ok: true, value: { stopAgents: results } }) as never
    command.mockResolvedValueOnce(response(requests.map(r => ({ target: r.target, status: 'stopped', runId: r.target.expectedRunId }))))
    const port = createStopAgentsPort(client, 'parent')
    expect(await port(requests)).toEqual(requests.map(r => ({ key: r.key, status: 'stopped' })))
    expect(command.mock.calls[0]![0]).toEqual({ type: 'stop_agents', threadId: 'parent', targets: requests.map(r => r.target) })
    const registry = { kind: 'native' as const, driver: { acpRegistry: { agentId: 'example' } }, expectedRunId: 'r', subagentId: 's' }
    command.mockResolvedValueOnce(response([{ target: structuredClone(registry), status: 'stopping', runId: 'r' }]))
    expect(await port([{ key: 'registry', target: registry }])).toEqual([{ key: 'registry', status: 'stopping' }])
    command.mockResolvedValueOnce(response([{ target: requests[0]!.target, status: 'stopping', runId: 'r0' }]))
    command.mockResolvedValueOnce(response([{ target: requests[0]!.target, status: 'stopped', runId: 'r0' }]))
    expect(await port(requests.slice(0, 1))).toEqual([{ key: 'k0', status: 'stopping' }])
    expect(await port(requests.slice(0, 1))).toEqual([{ key: 'k0', status: 'stopped' }])
    command.mockResolvedValueOnce(response([{ target: requests[1]!.target, status: 'stopped' }]))
    await expect(port(requests.slice(0, 1))).rejects.toThrow('target mismatch')
    command.mockResolvedValueOnce(response([{ target: requests[0]!.target, status: 'stopped', runId: 'wrong' }]))
    await expect(port(requests.slice(0, 1))).rejects.toThrow('runId')
    for (const status of ['stopped', 'stopping']) {
      command.mockResolvedValueOnce(response([{ target: requests[0]!.target, status }]))
      await expect(port(requests.slice(0, 1))).rejects.toThrow('runId')
    }
    for (const status of ['not_running', 'unsupported', 'failed']) {
      command.mockResolvedValueOnce(response([{ target: requests[0]!.target, status }]))
      expect(await port(requests.slice(0, 1))).toEqual([{ key: 'k0', status }])
    }
    command.mockResolvedValueOnce(response([{}, {}]))
    await expect(port(requests.slice(0, 1))).rejects.toThrow('extra results')
    command.mockResolvedValueOnce({ type: 'command_result', reqId: 'x', ok: false, error: { code: 'internal', reason: 'failure', message: 'host failure', retryable: false } })
    await expect(port(requests.slice(0, 1))).rejects.toThrow('host failure')
    host.close()
  })
})
