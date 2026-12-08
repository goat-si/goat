import { afterEach, describe, expect, it } from 'vitest';
import { loadWebLocale, setWebLocaleForTest } from '../../../../i18n/index.ts';
import { workSummaryList, workSummaryPhrase, workSummaryGoat, workSummaryGoatAction, workSummaryExtra, workSummarySentence } from '../../../../i18n/workSummary.ts';
import { summarizeToolGroup } from '../../../../../../../packages/v1/client-runtime/src/work-log/presentation.ts';

afterEach(() => setWebLocaleForTest(null));
describe('localized GOAT tool summaries', () => {
  for (const [locale, cases] of [
    ['ko', [
      ['goat_project_create', 2, 'completed', '프로젝트 등록: 2'],
      ['goat_thread_send', 2, 'completed', '메시지 전송: 2'],
      ['goat_worktree_status', 2, 'completed', '작업 트리 상태 확인: 2'],
      ['goat_project_create', 1, 'failed', '프로젝트 등록: 1 시도'],
    ]],
    ['ru', [
      ['goat_project_create', 1, 'completed', 'Зарегистрировано проектов: 1'],
      ['goat_project_create', 2, 'completed', 'Зарегистрировано проектов: 2'],
      ['goat_project_create', 5, 'completed', 'Зарегистрировано проектов: 5'],
      ['goat_thread_send', 2, 'completed', 'Отправлено сообщений: 2'],
      ['goat_worktree_status', 2, 'completed', 'Проверок состояния рабочих деревьев: 2'],
      ['goat_project_create', 1, 'failed', 'Попытка: Зарегистрировано проектов: 1'],
    ]],
  ] as const) {
    for (const [tool, count, status, expected] of cases) {
      it(`${locale}: ${tool} ${status} ${count}`, async () => {
        await loadWebLocale(locale); setWebLocaleForTest(locale);
        const localization = { action: workSummaryPhrase, list: workSummaryList, sentence: workSummarySentence, extra: workSummaryExtra, goat: workSummaryGoat, goatAction: workSummaryGoatAction };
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
    const localization = { action: workSummaryPhrase, list: workSummaryList, sentence: workSummarySentence, extra: workSummaryExtra, goat: workSummaryGoat, goatAction: workSummaryGoatAction };
    const entry = { id: '1', createdAt: '2026-12-07T00:00:00Z', label: 'device_list', toolTitle: 'device_list', tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: 'completed' as const };
    expect(summarizeToolGroup([entry], localization).summary).toBe('기기 제어 1회 사용');
    expect(summarizeToolGroup([{ ...entry, toolLifecycleStatus: 'failed' }], localization).summary).toBe('기기 제어 1회 사용 시도');
  });


  it('keeps the builder counts and the requested-only thread creation (review P2s on #4205)', async () => {
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    expect(workSummaryGoatAction('link-pr', 1, 'Linked 5 pull requests')).toBe('풀 리퀘스트 연결: 5');
    expect(workSummaryGoatAction('attachment-send', 1, 'Sent 3 attachments to 1 thread')).toBe('첨부 파일 전송: 3');
    expect(workSummaryGoatAction('thread-create', 2, 'Requested thread creation 2 times')).toBe('스레드 생성 요청: 2');
    expect(workSummaryGoatAction('thread-create', 2, 'Created 2 threads')).toBe('스레드 생성: 2');
    expect(workSummaryGoatAction('link-pr', 2, 'Linked pull requests')).toBe('풀 리퀘스트 연결: 2');
  });
});
