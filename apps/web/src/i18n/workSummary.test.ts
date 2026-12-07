import { afterEach, describe, expect, it } from 'vitest';
import { loadWebLocale, setWebLocaleForTest } from './index.ts';
import { workSummaryList, workSummaryPhrase, workSummaryGoat, workSummaryExtra } from './workSummary.ts';
import { summarizeToolGroup } from '../v1/packages/client-runtime/src/work-log/presentation.ts';

afterEach(() => setWebLocaleForTest(null));

describe('work summary phrases', () => {
  it('selects English singular and plural', async () => {
    setWebLocaleForTest('en');
    expect(workSummaryPhrase('other', 1)).toBe('Used 1 tool');
    expect(workSummaryPhrase('other', 2)).toBe('Used 2 tools');
    expect(workSummaryPhrase('edit', 1)).toBe('Changed 1 file');
    expect(workSummaryPhrase('command', 2)).toBe('Ran 2 commands');
    expect(workSummaryList(['a', 'b', 'c'])).toBe('a, b, and c');
  });
  it('uses Korean phrases and conjunction order', async () => {
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    expect(workSummaryPhrase('other', 1)).toBe('도구 1개 사용');
    expect(workSummaryPhrase('other', 2)).toBe('도구 2개 사용');
    expect(workSummaryList([workSummaryPhrase('other', 1), workSummaryPhrase('edit', 1), workSummaryPhrase('command', 2)])).toBe('도구 1개 사용, 파일 1개 변경 및 명령 2개 실행');
  });
  it('selects Russian one, few and many', async () => {
    await loadWebLocale('ru'); setWebLocaleForTest('ru');
    expect(workSummaryPhrase('other', 1)).toBe('Использован 1 инструмент');
    expect(workSummaryPhrase('other', 2)).toBe('Использовано 2 инструмента');
    expect(workSummaryPhrase('other', 5)).toBe('Использовано 5 инструментов');
    expect(workSummaryGoat('browser', 3, true)).toBe('Использований браузера: 3');
    expect(workSummaryGoat('device', 2, false)).toBe('Попыток управлять устройством: 2');
    expect(workSummaryPhrase('edit', 21)).toBe('Изменён 21 файл');
    expect(workSummaryPhrase('command', 3)).toBe('Выполнено 3 команды');
  });
  it('localizes completed and failed GOAT device summaries through the real builder', async () => {
    await loadWebLocale('ko'); setWebLocaleForTest('ko');
    const localization = { action: workSummaryPhrase, list: workSummaryList, extra: workSummaryExtra, goat: workSummaryGoat };
    const entry = { id: '1', createdAt: '2026-12-07T00:00:00Z', label: 'device_list', toolTitle: 'device_list', tone: 'tool' as const, itemType: 'dynamic_tool' as const, toolLifecycleStatus: 'completed' as const };
    expect(summarizeToolGroup([entry], localization).summary).toBe('기기 제어 1회 사용');
    expect(summarizeToolGroup([{ ...entry, toolLifecycleStatus: 'failed' }], localization).summary).toBe('기기 제어 1회 사용 시도');
  });

});
