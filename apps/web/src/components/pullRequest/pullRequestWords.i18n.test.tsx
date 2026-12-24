// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { pullRequestReactionTooltip, PULL_REQUEST_REACTION_ORDER } from "@goat2/client/pull-request-reactions";
import type { PullRequestReviewThread } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { localizeForgeError } from "../../forge/localizeForgeError";
import { loadWebLocale, setWebLocaleForTest, webT } from "../../i18n/index";
import koJson from "../../i18n/translations/ko.ts";
import { ChangeBreakdownGrid } from "./ChangeBreakdownGrid";
import { PullRequestComposer } from "./PullRequestComposer";
import { PullRequestDiffCommitMenu } from "./PullRequestDiffCommitMenu";
import { PullRequestDiscussionContext, type PullRequestDiscussionControls } from "./PullRequestDiscussionContext";
import { PullRequestInlineDraft } from "./PullRequestInlineDraft";
import { PullRequestLabelPicker } from "./PullRequestLabelPicker";
import { PullRequestMarkdown } from "./PullRequestMarkdown";
import { PullRequestMoreReplies } from "./PullRequestMoreReplies";
import { PullRequestOrphanThreads } from "./PullRequestOrphanThreads";
import { PullRequestPeopleContext, type PullRequestPeopleControls } from "./PullRequestPeopleContext";
import { ReviewThreadCard } from "./PullRequestReviewAnnotation";
import { PullRequestReviewContext, type PullRequestReviewControls } from "./PullRequestReviewContext";
import { PullRequestReviewForm } from "./PullRequestReviewForm";
import { PullRequestReviewerPicker } from "./PullRequestReviewerPicker";
import { PullRequestReactionBar } from "./PullRequestReactions";
import { PullRequestStaleInlineDraft } from "./PullRequestStaleInlineDraft";
import { PullRequestStaleReviewComments } from "./PullRequestStaleReviewComments";
import { PullRequestTitleEditor } from "./PullRequestTitleEditor";
import { PULL_REQUEST_STATE_PRESENTATION } from "./pullRequestIcons";
import { reactionTooltip } from "../../forge/pullRequestReactionText";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const ko: Record<string, string> = koJson;
const word = (key: string, vars: Record<string, string | number> = {}) =>
  (ko[key] ?? "missing " + key).replace(/\{(\w+)\}/gu, (match, name: string) => String(vars[name] ?? match));
const noop = () => {};
const yes = () => Promise.resolve(true);

let root: Root;
let view: HTMLDivElement;
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  view = document.createElement("div");
  document.body.appendChild(view);
  root = createRoot(view);
});
afterEach(() => {
  act(() => root.unmount());
  view.remove();
  setWebLocaleForTest(null);
});
const show = (element: ReactNode) => act(() => root.render(element));
const labels = () => [...view.querySelectorAll("[aria-label]")].map((element) => element.getAttribute("aria-label"));
const buttons = () => [...view.querySelectorAll("button")].map((element) => element.textContent);
const press = (name: string) => act(() => {
  const button = [...document.querySelectorAll("button")].find((element) => element.textContent === name || element.getAttribute("aria-label") === name);
  if (!button) throw new Error("no button " + name);
  button.click();
});

const revision = { baseSha: "base", headSha: "head" };
const lineComment = { id: "c1", path: "src/a.ts", body: "본문", position: { kind: "added" as const, newLine: 3 }, sourceRevision: revision };
const thread = {
  id: "t1", path: "src/a.ts", line: 7, side: "right", isResolved: false, isOutdated: true, canResolve: true, commentCount: 3,
  comments: [{ id: "m1", author: null, body: "본문", createdAt: "2026-01-01T00:00:00Z", url: "https://github.com/a/b/pull/1#discussion_r1", canEdit: true }],
} as unknown as PullRequestReviewThread;
const controls: PullRequestDiscussionControls = {
  pending: false, blocked: false, canEdit: () => true, canDelete: () => false, canDismissReview: false, canReact: () => true, canReply: true,
  canResolve: () => true, draft: (_key, fallback) => fallback, setDraft: noop, edit: yes, deleteComment: yes, dismissReview: yes, react: yes, reply: yes, resolve: yes,
};
const review: PullRequestReviewControls = {
  revision, canInline: true, canRange: true, pending: false, blocked: false, verdicts: ["comment", "approve", "request-changes"], canRecover: true,
  canSubmitReview: true, comments: [], stale: [lineComment], working: null, staleWorking: [lineComment], staleSummaries: [{ revision, body: "요약" }],
  draftsAllowed: false, summary: "", requestChangesSummaryRequired: true, error: null, add: () => true, edit: noop, remove: noop, setSummary: noop,
  setWorking: noop, move: () => true, discardSummary: noop, submit: yes,
};

describe("pull request detail in Korean", () => {
  it("shows a review thread, its actions and its reply form", () => {
    show(<PullRequestDiscussionContext value={controls}><ReviewThreadCard thread={thread} cwd="/repo" /></PullRequestDiscussionContext>);
    expect(view.textContent).toContain(word("prDetail.threadOpen") + " · " + word("prDetail.commentsOther", { count: 3 }));
    expect(view.textContent).toContain(word("prDetail.outdated"));
    expect(view.textContent).toContain(word("prDetail.moreRepliesOther", { count: 2 }));
    expect(view.textContent).toContain(word("prDetail.viewOnHost"));
    expect(labels()).toEqual(expect.arrayContaining([word("prDetail.resolveThread"), word("prDetail.editComment"), word("prDetail.addReaction"), word("prDetail.replyToThread")]));
    press(word("prDetail.replyToThread"));
    expect(view.querySelector("textarea")?.placeholder).toBe(word("prDetail.reply"));
    expect(labels()).toEqual(expect.arrayContaining([word("prDetail.replyToReviewThread"), word("prDetail.sendReply")]));
    press(word("prDetail.editComment"));
    expect(labels()).toContain(word("prDetail.saveComment"));
    expect(buttons()).toContain(word("pullRequest.cancel"));
  });

  it("follows a language change without a new mount", () => {
    setWebLocaleForTest("en");
    show(<PullRequestMoreReplies moreReplies={1} hasMoreReplies url={null} />);
    expect(view.textContent).toBe("1 more reply");
    act(() => setWebLocaleForTest("ko"));
    expect(view.textContent).toBe(word("prDetail.moreRepliesOne", { count: 1 }));
  });

  it("shows the review form with its warnings and verdicts", () => {
    show(<PullRequestReviewContext value={review}><PullRequestReviewForm onSubmitted={noop} /></PullRequestReviewContext>);
    for (const key of ["prDetail.commentPermissionsChanged", "prDetail.staleWorkingComment", "prDetail.staleSummary", "prDetail.staleLineComments", "prDetail.discardSummary", "prDetail.discardComment", "prDetail.submitReview", "prDetail.comment"]) expect(view.textContent).toContain(word(key));
    expect(view.querySelector("textarea")?.placeholder).toBe(word("prDetail.summaryOrComments"));
    expect(labels()).toEqual(expect.arrayContaining([word("prDetail.reviewSummary"), word("prDetail.reviewVerdict")]));
    show(<PullRequestReviewContext value={{ ...review, canSubmitReview: false, working: lineComment }}><PullRequestReviewForm onSubmitted={noop} /></PullRequestReviewContext>);
    for (const key of ["prDetail.reviewUnavailable", "prDetail.finishInlineDraft", "sidebar.row.discardDraft"]) expect(view.textContent).toContain(word(key));
  });

  it("shows the composer", () => {
    const composer = (value: PullRequestReviewControls) => <PullRequestReviewContext value={value}><PullRequestComposer canComment followUp="close" disabled={false} uncertain={false} body="본문" setBody={noop} onSubmit={yes} /></PullRequestReviewContext>;
    show(composer({ ...review, comments: [lineComment, { ...lineComment, id: "c2" }] }));
    expect(labels()).toContain(word("prDetail.reviewCommentsPendingOther", { count: 2 }));
    show(composer(review));
    press(word("prDetail.commentOnPr"));
    const popup = document.querySelector('[aria-label="' + word("prDetail.composer") + '"]');
    for (const key of ["prDetail.comment", "prDetail.review", "prDetail.closeWithComment", "prDetail.postComment"]) expect(popup?.textContent).toContain(word(key));
    expect(popup?.querySelector('[aria-label="' + word("prDetail.commentOnThisPr") + '"]')?.getAttribute("placeholder")).toBe(word("prDetail.leaveComment"));
    expect(popup?.querySelector('[aria-label="' + word("prDetail.closeComposer") + '"]')).not.toBeNull();
  });

  it("shows the label and reviewer pickers", () => {
    const people = {
      scopeKey: "s", version: 0, pending: false, blocked: false, labelAllowed: true, reviewerAllowed: true, reviewerSearchable: false, uncertain: false, overlays: {},
      labelDisabledReason: "", reviewerDisabledReason: "", labelLoading: false, reviewerLoading: false, labelError: null, reviewerError: null, loadLabels: () => Promise.resolve(), loadReviewers: () => Promise.resolve(),
      labels: { candidates: [], truncated: true },
      reviewers: { candidates: [{ id: "1", login: "core", name: null, avatarUrl: null, kind: "team", isRequested: true }], truncated: true },
      search: null, searchQuery: null, searchLoading: false, searchError: null,
    } as unknown as PullRequestPeopleControls;
    show(<PullRequestPeopleContext value={people}><PullRequestLabelPicker /></PullRequestPeopleContext>);
    press(word("prDetail.changeLabels"));
    expect(document.body.textContent).toContain(word("prDetail.noLabels"));
    expect(document.body.textContent).toContain(word("prDetail.labelsTruncated"));
    expect(document.querySelector("input")?.placeholder).toBe(word("prDetail.searchLabels"));
    show(<PullRequestPeopleContext value={people}><PullRequestReviewerPicker key="reviewers" /></PullRequestPeopleContext>);
    press(word("prDetail.requestReview"));
    expect(document.body.textContent).toContain("core" + word("prDetail.team"));
    expect(document.body.textContent).toContain(word("prDetail.reviewersUnsearchable"));
    expect(document.querySelector('[aria-label="' + word("prDetail.alreadyAsked") + '"]')).not.toBeNull();
  });

  it("shows drafts that lost their line and conversations outside the diff", () => {
    show(<>
      <PullRequestStaleInlineDraft text="본문" reanchoring={false} canReanchor onReanchor={noop} onDiscard={noop} />
      <PullRequestStaleReviewComments comments={[lineComment]} moving={false} canMove onMove={noop} onCancel={noop} />
      <PullRequestOrphanThreads threads={[thread]} placedThreadIds={new Set()} allPagesLoaded open onOpenChange={noop} renderThreadCard={() => null} />
      <PullRequestInlineDraft path="src/a.ts" line={3} text="본문" onTextChange={noop} onCancel={noop} onComment={noop} editing={false} stale={false} />
    </>);
    for (const key of ["prDetail.reanchorHint", "prDetail.reanchorDraft", "prDetail.staleComments", "prDetail.moveComment", "prDetail.orphansCurrent", "prDetail.addToReview"]) expect(view.textContent).toContain(word(key));
    expect(view.textContent).toContain(word("prDetail.conversationsOne", { count: 1 }));
    expect(view.textContent).toContain(word("common.memorySearchLineSingle", { line: 7 }));
    expect(labels()).toContain(word("prDetail.staleDraft"));
  });

  it("shows the title editor, the commit menu, the breakdown and videos", () => {
    show(<>
      <PullRequestTitleEditor title="제목" canEdit pending={false} onSave={yes} />
      <PullRequestDiffCommitMenu commits={[{ oid: "abcdef123456", messageHeadline: "커밋", committedDate: "2026-01-01T00:00:00Z" }]} commit={null} visibleCommitCount={30} onSelectedCommitChange={noop} onShowMore={noop} />
      <ChangeBreakdownGrid breakdown={{ code: { additions: 1200, deletions: 1 }, tests: { additions: 1, deletions: 0 }, mocks: { additions: 1, deletions: 0 }, generated: { additions: 1, deletions: 0 }, docs: { additions: 1, deletions: 0 } }} total={{ additions: 1204, deletions: 1 }} />
      <PullRequestMarkdown text={"https://example.com/demo.mp4"} cwd="/repo" environmentId={"goat2" as never} />
    </>);
    expect(labels()).toEqual(expect.arrayContaining([word("prDetail.editTitle"), word("prDetail.diffScope", { scope: word("prDetail.allCommits") })]));
    for (const key of ["threadPr.tab.code", "pullRequestPanel.kindTests", "pullRequestPanel.kindMocks", "pullRequestPanel.kindGenerated", "providers.action.docs", "usage.tokens.totalColumn"]) expect(view.textContent).toContain(word(key));
    expect(view.textContent).toContain("+1,200");
    expect(view.innerHTML).toContain(word("prDetail.video"));
    press(word("prDetail.editTitle"));
    expect(labels()).toEqual(expect.arrayContaining([word("forge.pullRequestTitle"), word("prDetail.saveTitle")]));
  });

  it("names reactions", () => {
    show(<PullRequestReactionBar reactions={[{ content: "thumbs-up", count: 2, actors: ["jun"], viewerHasReacted: true }]} canReact pending={false} onToggle={yes} />);
    expect(labels()).toEqual(expect.arrayContaining([word("prDetail.reactionThumbsUp") + ", 2", word("prDetail.addReaction")]));
    expect(reactionTooltip({ content: "heart", count: 3, actors: ["jun"], viewerHasReacted: true }, webT, "ko")).toBe("하트 반응: 나, jun 및 다른 사람 1명");
  });

  it("words states and forge errors", () => {
    expect(PULL_REQUEST_STATE_PRESENTATION.merged.label).toBe(word("threadPr.state.merged"));
    expect(localizeForgeError("Pull request changed while loading. Refresh and try again.")).toBe(word("prDetail.changedWhileLoading"));
    expect(localizeForgeError("Could not load pull request timeline.")).toBe(word("prDetail.timelineLoadFailed"));
    expect(localizeForgeError("Not connected to the host.")).toBe(word("context.offline"));
    expect(localizeForgeError("GitHub says no")).toBe("GitHub says no");
  });
});

it("keeps the shared client's English for reaction tooltips", () => {
  setWebLocaleForTest("en");
  for (const content of PULL_REQUEST_REACTION_ORDER) for (const viewerHasReacted of [true, false]) for (const actors of [[], ["a"], ["a", "b"], ["a", "b", "c"], ["a", "b", "c", "d"]]) for (const extra of [0, 1, 2]) {
    const reaction = { content, viewerHasReacted, actors, count: Math.max(1, actors.length + extra) };
    expect(reactionTooltip(reaction, webT, "en")).toBe(pullRequestReactionTooltip(reaction));
  }
});
