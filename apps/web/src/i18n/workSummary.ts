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
  const locale = getWebLocale();
  // Korean phrases stand side by side with commas; the conjunction "및" joins nouns and reads as translated here.
  if (locale === 'ko') return labels.join(', ');
  return new Intl.ListFormat(locale, { style: 'long', type: 'conjunction' }).format(labels);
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

// GOAT orchestration tools other than browser and device (UX audit R1b): one count-neutral phrase per action and a
// shared frame for a call that did not go through. Whether it went through is read from GOAT 1's English label for the
// same calls ("Tried to …", "Could not …"), so the builder's own rules (a lost claim, refused guides) still decide.
const GOAT_ACTIONS = new Set<string>([
  'thread-send',
  'thread-create',
  'delegate',
  'thread-read',
  'thread-wait',
  'thread-watch',
  'thread-unwatch',
  'thread-watch-list',
  'thread-list',
  'thread-interrupt',
  'workflow-stop',
  'task-status',
  'background-wait',
  'task-cancel',
  'schedule-create',
  'schedule-list',
  'schedule-update',
  'schedule-delete',
  'schedule-run',
  'thread-configuration',
  'thread-configure',
  'thread-fork',
  'thread-merge',
  'thread-search',
  'thread-transfers',
  'thread-organize',
  'thread-update',
  'queue-list',
  'queue-read',
  'queue-edit',
  'queue-cancel',
  'queue-reorder',
  'queue-steer',
  'question-list',
  'question-read',
  'question-respond',
  'secret-request',
  'worktree-handoff',
  'worktree-list',
  'worktree-status',
  'worktree-inventory',
  'worktree-remove',
  'worktree-cleanup',
  'storage-usage',
  'storage-clean',
  'project-list',
  'project-read',
  'repository-snapshot',
  'project-create',
  'project-update',
  'project-delete',
  'project-clone',
  'environment-usage',
  'host-process-history',
  'host-resource-history',
  'worktree-diff-preview',
  'worktree-diff-file',
  'environment-read',
  'environment-update',
  'code-run',
  'host-status',
  'provider-diagnose',
  'ssh-host-list',
  'ssh-browse',
  'cloud-machine-list',
  'cloud-machine-change',
  'connection-list',
  'connection-add',
  'connection-remove',
  'ssh-thread-launch',
  'attachment-prepare',
  'attachment-list',
  'attachment-discard',
  'attachment-send',
  'link-pr',
  'write-pr',
  'unlink-pr',
  'watch-pr',
  'unwatch-pr',
  'list-prs',
  'write-pr-guides',
  'read-pr-guide',
  'read-pr',
  'read-pr-checks',
  'search-prs',
  'read-diff',
  'html-preview',
  'html-list',
  'message-show',
  'html-render',
  'capabilities',
  'channel-message',
  'channel-reply',
  'channel-task-read',
  'channel-task-move',
  'channel-task-report',
  'channel-bot-home-read',
  'channel-bot-home-claim',
  'channel-bot-list',
  'channel-bot-propose',
  'channel-notes-change',
]);

export function workSummaryGoatAction(action: string, count: number, englishLabel: string): string {
  if (!GOAT_ACTIONS.has(action)) return englishLabel;
  const locale = getWebLocale();
  // The English label carries the builder's own count (5 linked pull requests from one batch call, 3 attachments in one
  // message); the number of calls is the fallback when it names none.
  const counted = /\b(\d+)\b/.exec(englishLabel);
  const shown = counted ? Number(counted[1]) : count;
  // A thread creation whose result is unknown was only requested (GOAT 1: "Requested thread creation …").
  const key = action === 'thread-create' && englishLabel.startsWith('Requested ') ? 'ux.runtime.goat.thread-create-requested' : `ux.runtime.goat.${action}`;
  const label = webT(key as WebTranslationKey, { count: shown }, locale);
  return /^(Tried to|Could not) /.test(englishLabel) ? webT('ux.runtime.goat.tried', { label }, locale) : label;
}
