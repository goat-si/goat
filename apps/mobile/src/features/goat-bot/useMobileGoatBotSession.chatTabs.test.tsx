import "./useMobileGoatBotSession.testHarness";
import { act } from "react";
import { BotProfile, EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import {
  bot,
  environment,
  harness,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import * as botSessions from "./useMobileGoatBotSession";
import { mobileGoatBotMemberActive, syncMobileGoatBotMembers } from "./mobileGoatBotMembers";
import * as fileOwnership from "../../lib/composerAttachmentFiles";

// Bot chat tabs on mobile (#4246): a chat tab shows, and sends to, its own thread with the bot's identity.
beforeEach(setupSession);
afterEach(unmountSession);

const decodeProfile = Schema.decodeSync(BotProfile);
const research = (
  env: EnvironmentId,
  chatTabs?: ReadonlyArray<{ threadId: string; closedAt?: string }>,
) =>
  decodeProfile({
    botId: "research",
    role: "member",
    name: "Research",
    avatar: null,
    purpose: "",
    defaultModelSelection: null,
    defaultProjectId: null,
    environmentId: env,
    sessionThreadId: "thread-research",
    ...(chatTabs ? { chatTabs } : {}),
    createdAt: "2026-12-08T00:00:00.000Z",
    updatedAt: "2026-12-08T00:00:00.000Z",
    state: "active",
  });

function captureSend() {
  const sent = Promise.withResolvers<{ conversationKey: string; replyAddress: object }>();
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.resolve(args.input);
      return { _tag: "Success", value: { inputId: "accepted", state: "accepted" } };
    }
    return { _tag: "Success", value: harness.botRef };
  });
  return sent.promise;
}

it("lets every open chat of a live bot send, and none of a closed tab", () => {
  const env = EnvironmentId.make("tabs-sync");
  syncMobileGoatBotMembers(env, [
    research(env, [
      { threadId: "tab-open" },
      { threadId: "tab-closed", closedAt: "2026-12-08T01:00:00.000Z" },
    ]),
  ]);
  expect(mobileGoatBotMemberActive(env, "thread-research")).toBe(true);
  expect(mobileGoatBotMemberActive(env, "tab-open")).toBe(true);
  expect(mobileGoatBotMemberActive(env, "tab-closed")).toBe(false);
});

it("sends a member's chat tab message to that tab's thread", async () => {
  const env = EnvironmentId.make("member-tab");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  view.member = research(env, [{ threadId: "tab-1" }]);
  view.chatThreadId = ThreadId.make("tab-1");
  const sent = captureSend();
  await render();
  expect(view.session.threadId).toBe("tab-1");
  await act(async () => {
    expect(view.session.onSend("draft the summary")).toBe(true);
  });
  expect(await sent).toMatchObject({
    conversationKey: "tab-1",
    replyAddress: { kind: "goat", environmentId: env, threadId: "tab-1" },
  });
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("aborts and retains each bot's active transfer until it settles", async () => {
  const env = EnvironmentId.make("parallel-uploads");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.key.mockReturnValueOnce("main-upload").mockReturnValueOnce("member-upload");
  const first = {
    id: "first",
    type: "file" as const,
    name: "a.pdf",
    mimeType: "application/pdf",
    sizeBytes: 42,
    fileUri: "file:///documents/parallel-a.pdf",
  };
  const second = { ...first, id: "second", fileUri: "file:///documents/parallel-b.pdf" };
  const signals: AbortSignal[] = [];
  const transfers = [Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const started = [Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  harness.transfer.mockImplementation((_uri, _url, options) => {
    const index = signals.length;
    signals.push(options.signal);
    started[index]!.resolve();
    return transfers[index]!.promise;
  });
  harness.upload.mockImplementation(async (input) => {
    input.onMinted("pending-file");
    await input.transport("https://example.test/upload").done;
    return { status: "uploaded", attachmentId: "pending-file" };
  });
  await render();
  await act(async () => {
    view.session.onSend("main", [first]);
    await started[0]!.promise;
  });
  view.member = research(env);
  await render();
  await act(async () => {
    view.session.onSend("member", [second]);
    await started[1]!.promise;
  });
  await act(async () => {
    await botSessions.disposeMobileGoatBotEnvironment(env);
  });
  expect(signals.map((signal) => signal.aborted)).toEqual([true, true]);
  expect(
    [first, second].map((file) => fileOwnership.isComposerAttachmentFileRetained(file.fileUri)),
  ).toEqual([true, true]);
  await act(async () => {
    transfers.forEach((transfer) => transfer.resolve());
    await Promise.all(transfers.map((transfer) => transfer.promise));
  });
  await vi.waitFor(() =>
    expect(
      [first, second].map((file) => fileOwnership.isComposerAttachmentFileRetained(file.fileUri)),
    ).toEqual([false, false]),
  );
});

it("sends the main bot's chat tab message to that tab, and the session thread without a tab (back-compat)", async () => {
  const env = EnvironmentId.make("main-tab");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  let sent = captureSend();
  await render();
  expect(view.session.threadId).toBe("bot");
  await act(async () => {
    expect(view.session.onSend("hello")).toBe(true);
  });
  expect(await sent).toMatchObject({ replyAddress: { threadId: "bot" } });

  view.chatThreadId = ThreadId.make("bot-tab");
  sent = captureSend();
  await render();
  expect(view.session.threadId).toBe("bot-tab");
  await act(async () => {
    expect(view.session.onSend("in the tab")).toBe(true);
  });
  expect(await sent).toMatchObject({
    conversationKey: "bot-tab",
    replyAddress: { threadId: "bot-tab" },
  });
  await botSessions.disposeMobileGoatBotEnvironment(env);
});
