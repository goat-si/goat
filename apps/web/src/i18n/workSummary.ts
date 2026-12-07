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
