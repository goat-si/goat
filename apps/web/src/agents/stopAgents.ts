import type { EngineDriver } from '@goat2/contracts-rs'
import type { AgentEntry } from './model'
import { webT } from '../i18n/index.ts'
import type { HostClient } from '../host/client.ts'
import type { ClientFrame } from '../host/wire.ts'

export type StopTarget =
  | { kind: 'thread'; threadId: string; expectedRunId: string }
  | { kind: 'native'; driver: string | EngineDriver; subagentId: string; expectedRunId: string }

export type StopStatus = 'stopped' | 'stopping' | 'not_running' | 'unsupported' | 'failed'
export interface StopResult { key: string; status: StopStatus; message?: string }
export interface StopRequest { key: string; target: StopTarget }
export type StopAgentsPort = (requests: readonly StopRequest[]) => Promise<readonly StopResult[]>

export function createStopAgentsPort(client: HostClient, parentThreadId: string): StopAgentsPort {
  return async requests => {
    if (!requests.length) return []
    const targets = requests.map(request => request.target)
    const response = await client.command({ type: 'stop_agents', threadId: parentThreadId, targets: targets as Extract<ClientFrame, { type: 'stop_agents' }>['targets'] })
    if (!response.ok) throw new Error(response.error ? `${response.error.reason}: ${response.error.message}` : 'stop_agents command failed without an error')
    const results = response.value?.stopAgents
    if (results === undefined) return []
    if (!Array.isArray(results) || results.length > requests.length) throw new Error('stop_agents: malformed or extra results')
    return results.map((result, index) => {
      const expected = targets[index]
      if (!expected) throw new Error(`stop_agents: missing target ${index}`)
      const target = result?.target
      const keys = expected.kind === 'thread' ? ['kind', 'threadId', 'expectedRunId'] : ['kind', 'driver', 'subagentId', 'expectedRunId']
      if (!result || typeof result !== 'object' || Object.keys(result).some(key => !['target', 'status', 'runId'].includes(key))) throw new Error(`stop_agents: malformed result ${index}`)
      if (!target || typeof target !== 'object' || Object.keys(target).length !== keys.length ||
          keys.some(key => key === 'driver' && target.kind === 'native' && expected.kind === 'native'
            ? JSON.stringify(target.driver) !== JSON.stringify(expected.driver)
            : (target as unknown as Record<string, unknown>)[key] !== (expected as unknown as Record<string, unknown>)[key])) {
        throw new Error(`stop_agents: target mismatch at result ${index}`)
      }
      if (!['stopped', 'stopping', 'not_running', 'unsupported', 'failed'].includes(result.status) ||
          (['stopped', 'stopping'].includes(result.status) ? result.runId !== expected.expectedRunId : result.runId !== undefined)) {
        throw new Error(`stop_agents: malformed status or runId at result ${index}`)
      }
      const request = requests[index]
      if (!request) throw new Error(`stop_agents: missing request ${index}`)
      return { key: request.key, status: result.status as StopStatus }
    })
  }
}

export function stopTarget(entry: AgentEntry): StopTarget | null {
  if (!entry.canStop || !entry.runId) return null
  if (entry.origin === 'app_owned') {
    return entry.childThreadId ? { kind: 'thread', threadId: entry.childThreadId, expectedRunId: entry.runId } : null
  }
  return entry.driver && entry.subagentId
    ? { kind: 'native', driver: entry.registryDriver ?? entry.driver, subagentId: entry.subagentId, expectedRunId: entry.runId }
    : null
}

/** Serializes submissions per agent. The port owns idempotency for retries of stopping runs. */
export class StopAgentsController {
  private pending = new Set<string>()
  private pendingTargets = new Set<string>()
  private readonly port: StopAgentsPort
  constructor(port: StopAgentsPort) { this.port = port }

  async stop(entries: readonly AgentEntry[]): Promise<StopResult[]> {
    const requests: StopRequest[] = []
    const aliases = new Map<string, string[]>()
    // Stopping a workflow stops its agents.
    const workflows = new Set(entries.filter(entry => entry.isWorkflow && stopTarget(entry)).map(entry => entry.key))
    for (const entry of entries) {
      if (entry.workflowKey !== undefined && workflows.has(entry.workflowKey)) continue
      const target = stopTarget(entry)
      const identity = target && JSON.stringify(target)
      if (identity && aliases.has(identity)) {
        const known = aliases.get(identity)
        if (!known) continue
        known.push(entry.key)
        continue
      }
      if (target && identity && !this.pending.has(entry.key) && !this.pendingTargets.has(identity)) {
        this.pending.add(entry.key)
        this.pendingTargets.add(identity)
        aliases.set(identity, [entry.key])
        requests.push({ key: entry.key, target })
      }
    }
    if (!requests.length) return []
    try {
      const results = await this.port(requests)
      return requests.flatMap(({ key, target }) => {
        const result = results.find(result => result.key === key) ?? { key, status: 'failed' as const, message: webT('agents.stop.noResult') }
        const aliased = aliases.get(JSON.stringify(target)) ?? []
        return aliased.map(alias => ({ ...result, key: alias }))
      })
    } catch (error) {
      return requests.flatMap(({ target }) => (aliases.get(JSON.stringify(target)) ?? []).map(key => ({ key, status: 'failed' as const, message: error instanceof Error ? error.message : String(error) })))
    } finally {
      for (const { key, target } of requests) {
        this.pending.delete(key)
        this.pendingTargets.delete(JSON.stringify(target))
      }
    }
  }
}
