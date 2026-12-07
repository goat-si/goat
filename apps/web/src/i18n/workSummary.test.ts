import { afterEach, describe, expect, it } from 'vitest';
import { loadWebLocale, setWebLocaleForTest } from './index.ts';
import { workSummaryList, workSummaryPhrase, workSummaryGoat, workSummarySentence } from './workSummary.ts';

afterEach(() => setWebLocaleForTest(null));

describe('work summary phrases', () => {
  it('selects English singular and plural', async () => {
    setWebLocaleForTest('en');
    expect(workSummaryPhrase('other', 1)).toBe('Used 1 tool');
    expect(workSummaryPhrase('other', 2)).toBe('Used 2 tools');
    expect(workSummaryPhrase('edit', 1)).toBe('Changed 1 file');
    expect(workSummaryPhrase('command', 2)).toBe('Ran 2 commands');
    expect(workSummaryList(['a', 'b', 'c'])).toBe('a, b, and c');
    // The English catalog says what GOAT 1's builder says (client-runtime presentation.ts toolGroupActionLabel).
    expect(workSummaryPhrase('read', 1)).toBe('Read 1 file');
    expect(workSummaryPhrase('list', 3)).toBe('Listed files 3 times');
    expect(workSummaryPhrase('list-prs', 1)).toBe('Checked linked pull requests');
    expect(workSummaryPhrase('list-prs', 2)).toBe('Checked linked pull requests 2 times');
    expect(workSummarySentence([workSummaryPhrase('other', 1), workSummaryPhrase('edit', 1), workSummaryPhrase('command', 2)])).toBe('Used 1 tool, changed 1 file, and ran 2 commands');
  });
  it('continues a Spanish sentence in lower case and joins it the Spanish way', async () => {
    await loadWebLocale('es'); setWebLocaleForTest('es');
    expect(workSummarySentence([workSummaryPhrase('other', 1), workSummaryPhrase('edit', 1), workSummaryPhrase('command', 2)])).toBe('Se usó 1 herramienta, se cambió 1 archivo y se ejecutaron 2 comandos');
    // Source names keep their case: only the sentence joiner lowers a phrase's first letter.
    expect(workSummaryList(['GitHub', 'Slack'])).toBe('GitHub y Slack');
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

});
