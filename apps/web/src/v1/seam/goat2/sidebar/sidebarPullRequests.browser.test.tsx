// Lane goat2_pr_presentation_parity S1: the sidebar row shows a thread's linked pull requests as GOAT 1 does
// (v1 SidebarThreadRow.tsx:568-580,940-955 @916b5ccc1b2: the state-coloured PR glyph and number, "+N" for several,
// the stack count for a chain, and the hover list), fed from the host's ThreadCard.pullRequests.
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import type { ThreadCard, ThreadCardPullRequest } from '@goat2/contracts-rs';
import { HostProvider } from '../../../../host/HostProvider';
import { HostClient } from '../../../../host/client';
import { memoryStorage } from '../../../../host/outbox';
import { demoWorld } from '../../../../host/demoWorld';
import { blankCard, FakeHost } from '../../../../host/fakeHost';
import { ThreadMode } from '../../../../threads/ThreadMode';
import { DEFAULT_UI } from '../../../../ui-state/uiState';
import '../../../../app.css';

function pr(number: number, state: ThreadCardPullRequest['state'], title: string, o: Partial<ThreadCardPullRequest> = {}): ThreadCardPullRequest {
  return { host: 'github.com', repository: 'goat-si/goat', number, url: 'https://github.com/goat-si/goat/pull/' + number, state, title, headBranch: 'goat2_pr_' + number, baseBranch: 'goat2', isDraft: false, linkedAt: '2026-12-05T01:00:00Z', updatedAt: '2026-12-05T01:0' + (number % 10) + ':00Z', ...o };
}

it('shows each thread row pull request with its state, number, count and hover list', async () => {
  await page.viewport(1440, 1700);
  const world = demoWorld();
  for (const id of Object.keys(world.threads)) if (world.threads[id]!.card.kind !== 'bot') delete world.threads[id];
  const at = new Date(Date.now() - 60_000).toISOString();
  const add = (id: string, title: string, pullRequests: ThreadCardPullRequest[]) => {
    const card: ThreadCard = { ...blankCard(id, 'user', title, at, { botId: null, parent: null, model: 'test', cwd: '/demo' }), latestAnswerExcerpt: 'done', unread: true, settledOverride: 'active', pullRequests };
    world.threads[id] = { card, lines: [] };
  };
  add('pr-open', 'Open PR thread', [pr(41, 'open', 'feat: open work', { checksState: 'failing' })]);
  add('pr-draft', 'Draft PR thread', [pr(42, 'open', 'wip: draft work', { isDraft: true })]);
  add('pr-merged', 'Merged PR thread', [pr(43, 'merged', 'fix: merged work', { mergedAt: '2026-12-05T02:00:00Z' })]);
  add('pr-closed', 'Closed PR thread', [pr(44, 'closed', 'chore: closed work', { closedAt: '2026-12-05T02:00:00Z' })]);
  add('pr-many', 'Several PRs thread', [pr(45, 'open', 'feat: first'), pr(46, 'merged', 'feat: second', { headBranch: 'other', baseBranch: 'goat2' })]);
  add('pr-unknown', 'Unknown state PR thread', [pr(47, 'reopening' as ThreadCardPullRequest['state'], 'feat: future state')]);
  const fake = new FakeHost(world);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: 'integration' });
  const host = document.createElement('div'); host.style.cssText = 'width:1400px;height:1660px'; document.body.append(host);
  const root = createRoot(host);
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: 'threads', threadId: 'pr-open' }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
    const badge = (prefix: string) => host.querySelector<HTMLElement>('[aria-label^="' + prefix + '"]');
    await vi.waitFor(() => expect(host.textContent).toContain('Open PR thread'), { timeout: 10_000 });
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await page.screenshot({ element: host, path: '../../../../../../.vitest/pr-presentation-sidebar-before.png' });
    await vi.waitFor(() => expect(host.textContent).toContain('Several PRs thread'), { timeout: 5_000 });
    await vi.waitFor(() => expect(badge('PR #41')).not.toBeNull(), { timeout: 5_000 });
    // GOAT 1 tones: open green, draft muted, merged violet, closed red (pullRequestPresentation.tsx PULL_REQUEST_STATE_PRESENTATION).
    expect(badge('PR #41')!.getAttribute('aria-label')).toBe('PR #41 - Open: feat: open work');
    expect(badge('PR #41')!.textContent).toBe('41');
    expect(badge('PR #42')!.getAttribute('aria-label')).toBe('PR #42 - Draft: wip: draft work');
    expect(badge('PR #43')!.getAttribute('aria-label')).toBe('PR #43 - Merged: fix: merged work');
    expect(badge('PR #44')!.getAttribute('aria-label')).toBe('PR #44 - Closed: chore: closed work');
    const tone = (prefix: string) => badge(prefix)!.querySelector('span')!.className;
    expect(tone('PR #41')).toContain('text-pr-open');
    expect(tone('PR #42')).toContain('text-muted-foreground');
    expect(tone('PR #43')).toContain('text-pr-merged');
    expect(tone('PR #44')).toContain('text-pr-closed');
    // The tones resolve to three different colours on screen.
    const colour = (prefix: string) => getComputedStyle(badge(prefix)!.querySelector('svg')!).color;
    expect(new Set([colour('PR #41'), colour('PR #43'), colour('PR #44')]).size).toBe(3);
    // Several linked: the current one plus "+N", overall open, as GOAT 1 shows it.
    const many = badge('PR #45')!;
    expect(many.getAttribute('aria-label')).toBe('PR #45 - Open: feat: first, and 1 more linked; overall open');
    expect(many.textContent).toBe('+2');
    // A state this client does not know shows the number with no state, never a guessed one.
    expect(badge('PR #47')?.getAttribute('aria-label') ?? '').toBe('PR #47, status pending');
    await page.screenshot({ element: host, path: '../../../../../../.vitest/pr-presentation-sidebar-rows.png' });
    // Hover lists every linked pull request with its own state glyph and title (ThreadPullRequestsMiniList).
    await page.elementLocator(many.querySelector('svg')!).hover();
    await vi.waitFor(() => expect(document.body.textContent).toContain('feat: second'));
    expect(document.body.textContent).toContain('#46');
    await page.screenshot({ element: host, path: '../../../../../../.vitest/pr-presentation-sidebar-popover.png' });
  } finally { root.unmount(); client.close(); host.remove(); }
});

