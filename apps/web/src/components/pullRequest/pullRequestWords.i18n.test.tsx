// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { PullRequestReviewThread } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index";
import koJson from "../../i18n/translations/ko.ts";
import { PullRequestDiscussionContext, type PullRequestDiscussionControls } from "./PullRequestDiscussionContext";
import { PullRequestInlineDraft } from "./PullRequestInlineDraft";
import { PullRequestMoreReplies } from "./PullRequestMoreReplies";
import { PullRequestOrphanThreads } from "./PullRequestOrphanThreads";
import { ReviewThreadCard } from "./PullRequestReviewAnnotation";
import { PullRequestReviewContext, type PullRequestReviewControls } from "./PullRequestReviewContext";
import { PullRequestReviewForm } from "./PullRequestReviewForm";
import { PullRequestStaleInlineDraft } from "./PullRequestStaleInlineDraft";
import { PullRequestStaleReviewComments } from "./PullRequestStaleReviewComments";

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
});
