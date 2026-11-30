import { describe, expect, it } from 'vitest';
import type { AgentEntry } from '../../../../agents/model.ts';
import { line, item } from '../../../../host/fakeHost.ts';
import type { LogLine } from '../../../../host/wire.ts';
import { deriveTimelineEntriesFromVisibleTurnItems } from '../../../session-logic.ts';
import { deriveMessagesTimelineRows } from '../../../components/chat/MessagesTimeline.logic.ts';
import { projectGoat2Thread } from './projectThread.ts';
import { createAgentRowsFilter } from './projectAgents.ts';

const at = '2026-11-28T01:00:00.000Z';
const agent = (patch: Partial<AgentEntry> = {}): AgentEntry => ({ key: 'a', origin: 'provider_native', parentThreadId: 't', childThreadId: null, driver: 'd', subagentId: 's', title: null, task: null, providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false, createdAt: null, updatedAt: null, summary: null, canOpen: false, canStop: false, canOpenDetail: false, ...patch });
const done = (seq: number, body: Record<string, unknown> & { type: string }): LogLine => line(seq, at, { type: 'item.completed', runId: 'r', engineLocator: null, item: item('t', 'r', `i${seq}`, at, body as never) });
const native = (id: string, child: string | null = null) => ({ type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: id, providerInstanceId: 'p', childThreadId: child, prompt: 'task', result: null });
const created = (id: string) => ({ type: 'thread_created', targetThreadId: id, targetRunId: null, targetProviderInstanceId: 'p', targetModel: 'm' });
function view(items: LogLine[]) {
  const lines = [line(1, at, { type: 'run.started', runId: 'r', inputIds: [], generation: 1, engineRef: null }), ...items, done(90, { type: 'assistant_message', messageId: 'm', text: 'done', streaming: false }), line(91, at, { type: 'run.finished', runId: 'r', outcome: 'completed' })];
  const projection = projectGoat2Thread({ threadId: 't', lines, streaming: {} });
  const timelineEntries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projection.visibleTurnItems, optimisticMessages: [] });
  return { projection, rows: deriveMessagesTimelineRows({ timelineEntries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set(['r' as never]) }) };
}
describe('agent rows filter', () => {
  it('matches native identity, preserves unmatched grouped agents and input', () => {
    const { rows, projection } = view([done(2, native('s')), done(3, native('other'))]);
    const event = rows.find(r => r.kind === 'event' && r.projectedItem.item.type === 'subagent');
    expect(event?.kind === 'event' && event.subagents?.length).toBe(2);
    const filter = createAgentRowsFilter([agent()]);
    const filtered = filter(rows);
    const kept = filtered.find(r => r.kind === 'event' && r.projectedItem.item.type === 'subagent');
    expect(kept?.kind === 'event' && kept.subagents?.length).toBe(1);
    expect(event?.kind === 'event' && event.subagents?.length).toBe(2);
    expect(projection.visibleTurnItems.filter(i => i.item.type === 'subagent')).toHaveLength(2);
    expect(filter(rows)).toEqual(filtered);
  });
  it('does nothing for absent or unmatched identities and filters by child identity', () => {
    const { rows } = view([done(2, native('s', 'child'))]);
    expect(createAgentRowsFilter([])(rows)).toBe(rows);
    expect(createAgentRowsFilter([agent({ parentThreadId: 'other' })])(rows)).toBe(rows);
    expect(createAgentRowsFilter([agent({ driver: 'other' })])(rows)).toBe(rows);
    expect(createAgentRowsFilter([agent({ driver: 'other', childThreadId: 'child' })])(rows).some(r => r.kind === 'event' && r.projectedItem.item.type === 'subagent')).toBe(false);
  });
  it('handles target arrival, multiple targets and preserves created-thread summaries', () => {
    const { rows } = view([done(2, created('c1')), done(3, created('c2'))]);
    const cards = rows.find(r => r.kind === 'thread-cards');
    const toggle = rows.find(r => r.kind === 'work-toggle');
    expect(cards?.kind === 'thread-cards' && cards.targets).toHaveLength(2);
    expect(toggle?.kind === 'work-toggle' && toggle.summary).toContain('Created 2 threads');
    expect(createAgentRowsFilter([agent()])(rows)).toBe(rows);
    const filtered = createAgentRowsFilter([agent({ childThreadId: 'c1' })])(rows);
    expect(filtered.find(r => r.kind === 'thread-cards')).toMatchObject({ targets: [{ threadId: 'c2' }] });
    expect(filtered.find(r => r.kind === 'work-toggle')).toBe(toggle);
    expect(createAgentRowsFilter([agent({ childThreadId: 'c1' }), agent({ childThreadId: 'c2' })])(rows).some(r => r.kind === 'thread-cards')).toBe(false);
  });
});
