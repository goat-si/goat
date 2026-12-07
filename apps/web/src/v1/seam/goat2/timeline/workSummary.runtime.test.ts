import { afterEach, describe, expect, it } from 'vitest';
import { loadWebLocale, setWebLocaleForTest } from '../../../../i18n/index.ts';
import { workSummaryList, workSummaryPhrase, workSummaryGoat, workSummaryExtra } from '../../../../i18n/workSummary.ts';
import { summarizeToolGroup } from '../../../packages/client-runtime/src/work-log/presentation.ts';

afterEach(() => setWebLocaleForTest(null));
describe('localized GOAT tool summaries', () => {
  it('localizes GOAT project actions in English, Korean and Russian', async () => {
    const localization = { action: workSummaryPhrase, list: workSummaryList, extra: workSummaryExtra, goat: workSummaryGoat };
    const entries = (count: number) => Array.from({ length: count }, (_, index) => ({ id: String(index), createdAt: '2026-12-07T00:00:00Z', label: 'goat_project_create', toolTitle: 'goat_project_create', tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: 'completed' as const, input: { projectId: String(index) } }));
    setWebLocaleForTest('en');
    expect(summarizeToolGroup(entries(1), localization).summary).toBe('Registered 1 project');
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    expect(summarizeToolGroup(entries(2), localization).summary).toBe('프로젝트 2개 등록');
    await loadWebLocale('ru'); setWebLocaleForTest('ru');
    expect(summarizeToolGroup(entries(2), localization).summary).toBe('Зарегистрировано 2 проекта');
    expect(summarizeToolGroup(entries(5), localization).summary).toBe('Зарегистрировано 5 проектов');
  });
  it('localizes completed and failed GOAT device summaries through the real builder', async () => {
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    const localization = { action: workSummaryPhrase, list: workSummaryList, extra: workSummaryExtra, goat: workSummaryGoat };
    const entry = { id: '1', createdAt: '2026-12-07T00:00:00Z', label: 'device_list', toolTitle: 'device_list', tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: 'completed' as const };
    expect(summarizeToolGroup([entry], localization).summary).toBe('기기 제어 1회 사용');
    expect(summarizeToolGroup([{ ...entry, toolLifecycleStatus: 'failed' }], localization).summary).toBe('기기 제어 1회 사용 시도');
  });

});
