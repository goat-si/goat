import { getWebLocale, webT, type WebTranslationKey } from './index.ts';

export type SummaryAction = 'other' | 'edit' | 'command' | 'link-pr' | 'unlink-pr' | 'watch-pr' | 'unwatch-pr' | 'list-prs' | 'read' | 'list' | 'thread-create' | 'browser' | 'device' | 'search' | 'code-search' | 'update';

/** A whole translated action phrase, selected with the language's cardinal plural rules. */
export function workSummaryPhrase(action: SummaryAction, count: number): string {
  const locale = getWebLocale();
  const plural = new Intl.PluralRules(locale).select(count);
  const category = plural === 'one' || plural === 'few' || plural === 'many' ? plural : 'other';
  const key: WebTranslationKey = `ux.runtime.summary.${action}.${category}`;
  return webT(key, { count }, locale);
}

// Languages whose sentence continues in lower case after the first phrase ("Used 1 tool, changed 1 file and ..."). German
// phrases start with a number or a noun; Japanese, Korean and Chinese have no case.
const LOWER_CONTINUATION = new Set(['en', 'es', 'fr', 'pt-BR', 'ru']);

/** The whole summary sentence: the phrases joined the language's way, later phrases in sentence case where it has one. */
export function workSummarySentence(labels: string[]): string {
  const locale = getWebLocale();
  const lower = LOWER_CONTINUATION.has(locale);
  return workSummaryList(labels.map((label, index) => (index > 0 && lower ? label.charAt(0).toLocaleLowerCase(locale) + label.slice(1) : label)));
}

export function workSummaryList(labels: string[]): string {
  return new Intl.ListFormat(getWebLocale(), { style: 'long', type: 'conjunction' }).format(labels);
}

export function workSummaryExtra(kind: 'thought' | 'remaining' | 'sources' | 'integration' | 'explored', value: number | string, count?: number): string {
  const locale = getWebLocale();
  if (kind === 'explored') return webT('ux.runtime.summary.explored', { items: value }, locale);
  if (kind === 'sources') return webT('ux.runtime.summary.sources', { names: value }, locale);
  const category = (count ?? value) === 1 ? 'one' : 'other';
  if (kind === 'integration') return webT(category === 'one' ? 'ux.runtime.summary.integration.one' : 'ux.runtime.summary.integration.other', { names: value }, locale);
  if (kind === 'thought') return webT(category === 'one' ? 'ux.runtime.summary.thought.one' : 'ux.runtime.summary.thought.other', { count: value }, locale);
  return webT(category === 'one' ? 'ux.runtime.summary.remaining.one' : 'ux.runtime.summary.remaining.other', { count: value }, locale);
}

export function workSummaryGoat(action: 'browser' | 'device', count: number, completed: boolean): string {
  if (completed) return workSummaryPhrase(action, count);
  return webT(action === 'browser' ? 'ux.runtime.summary.tryBrowser' : 'ux.runtime.summary.tryDevice', { count });
}
