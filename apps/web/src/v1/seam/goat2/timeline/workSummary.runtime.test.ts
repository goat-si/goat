import { afterEach, describe, expect, it } from 'vitest';
import { loadWebLocale, setWebLocaleForTest } from '../../../../i18n/index.ts';
import { workSummaryList, workSummaryPhrase, workSummaryGoat, workSummaryExtra, workSummarySentence } from '../../../../i18n/workSummary.ts';
import { summarizeToolGroup } from '../../../packages/client-runtime/src/work-log/presentation.ts';

afterEach(() => setWebLocaleForTest(null));
describe('localized GOAT tool summaries', () => {
  it('localizes completed and failed GOAT device summaries through the real builder', async () => {
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    const localization = { action: workSummaryPhrase, list: workSummaryList, sentence: workSummarySentence, extra: workSummaryExtra, goat: workSummaryGoat };
    const entry = { id: '1', createdAt: '2026-12-07T00:00:00Z', label: 'device_list', toolTitle: 'device_list', tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: 'completed' as const };
    expect(summarizeToolGroup([entry], localization).summary).toBe('기기 제어 1회 사용');
    expect(summarizeToolGroup([{ ...entry, toolLifecycleStatus: 'failed' }], localization).summary).toBe('기기 제어 1회 사용 시도');
  });

});
