import { afterEach, describe, expect, it } from 'vitest';
import { loadWebLocale, setWebLocaleForTest } from '../../../../i18n/index.ts';
import { workSummaryList, workSummaryPhrase, workSummaryGoat, workSummaryExtra, workSummarySentence } from '../../../../i18n/workSummary.ts';
import { summarizeToolGroup } from '../../../packages/client-runtime/src/work-log/presentation.ts';

afterEach(() => setWebLocaleForTest(null));
describe('localized GOAT tool summaries', () => {
  for (const [locale, cases] of [
    ['ko', [
      ['goat_project_create', 2, 'completed', '프로젝트 2개 등록'],
      ['goat_thread_send', 2, 'completed', '메시지 2개 전송'],
      ['goat_worktree_status', 2, 'completed', '작업 트리 상태 2회 확인'],
      ['goat_project_create', 1, 'failed', '프로젝트 1개 등록 시도'],
    ]],
    ['ru', [
      ['goat_project_create', 1, 'completed', 'Зарегистрирован 1 проект'],
      ['goat_project_create', 2, 'completed', 'Зарегистрировано 2 проекта'],
      ['goat_project_create', 5, 'completed', 'Зарегистрировано 5 проектов'],
      ['goat_thread_send', 2, 'completed', 'Отправлено 2 сообщения'],
      ['goat_worktree_status', 2, 'completed', 'Состояние рабочих деревьев проверено 2 раза'],
      ['goat_project_create', 1, 'failed', 'Попытка зарегистрировать 1 проект'],
    ]],
  ] as const) {
    for (const [tool, count, status, expected] of cases) {
      it(`${locale}: ${tool} ${status} ${count}`, async () => {
        await loadWebLocale(locale); setWebLocaleForTest(locale);
        const localization = { action: workSummaryPhrase, list: workSummaryList, sentence: workSummarySentence, extra: workSummaryExtra, goat: workSummaryGoat };
        const entries = Array.from({ length: count }, (_, index) => ({
          id: String(index), createdAt: '2026-12-07T00:00:00Z', label: tool, toolTitle: tool,
          tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: status,
        }));
        expect(summarizeToolGroup(entries, localization).summary).toBe(expected);
      });
    }
  }
  it('localizes completed and failed GOAT device summaries through the real builder', async () => {
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    const localization = { action: workSummaryPhrase, list: workSummaryList, sentence: workSummarySentence, extra: workSummaryExtra, goat: workSummaryGoat };
    const entry = { id: '1', createdAt: '2026-12-07T00:00:00Z', label: 'device_list', toolTitle: 'device_list', tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: 'completed' as const };
    expect(summarizeToolGroup([entry], localization).summary).toBe('기기 제어 1회 사용');
    expect(summarizeToolGroup([{ ...entry, toolLifecycleStatus: 'failed' }], localization).summary).toBe('기기 제어 1회 사용 시도');
  });

});
