import { ChannelQuestionId, ChannelTaskId, EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

import { createGoatBotSendQueue } from "./sendQueue.ts";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const bot = { environmentId: EnvironmentId.make("env"), threadId: ThreadId.make("bot") };
const otherBot = { ...bot, threadId: ThreadId.make("other") };

function setup(canDispatch: (target: typeof bot) => boolean = () => true) {
  const calls: Array<{
    clientKey: string;
    text: string;
    reply: ReturnType<typeof deferred<{ requestKey: string }>>;
  }> = [];
  let key = 0;
  const changed = vi.fn();
  const queue = createGoatBotSendQueue({
    send: (message) => {
      const reply = deferred<{ requestKey: string }>();
      calls.push({ ...message, reply });
      return reply.promise;
    },
    canDispatch,
    onChange: changed,
    makeKey: () => `key-${++key}`,
    now: () => "2026-10-12T12:00:00Z",
  });
  return { queue, calls, changed };
}

describe("createGoatBotSendQueue", () => {
  it("does not persist retryable reasons and distinguishes permanent failures", async () => {
    const saves: Array<ReadonlyArray<Record<string, unknown>>> = [];
    let attempt = 0;
    const queue = createGoatBotSendQueue({
      send: async () => {
        if (attempt++ === 0) throw new Error("Pool is preparing");
        throw { attachmentProblem: "expired", message: "private detail" };
      },
      canDispatch: () => true,
      onChange: () => {},
      makeKey: () => "key",
      persist: async (records) => { saves.push(records as unknown as ReadonlyArray<Record<string, unknown>>); },
    });
    const key = queue.submit("hello", bot);
    await vi.waitFor(() => expect(queue.pendingInputs()[0]).toMatchObject({ failureReason: "Pool is preparing" }));
    expect(saves.flat().every((record) => !("failureReason" in record))).toBe(true);
    queue.retry(key);
    await vi.waitFor(() => expect(queue.pendingInputs()[0]).toMatchObject({ rejectionReason: "Attachment expired. Please re-attach the file." }));
    expect(queue.pendingInputs()[0]).not.toHaveProperty("failureReason");
    queue.dispose();
  });

  it("retains a retryable reason until retry starts", async () => {
    const { queue, calls } = setup();
    const key = queue.submit("hello", bot);
    calls[0]!.reply.reject(new Error("Pool is preparing"));
    await vi.waitFor(() => expect(queue.pendingInputs()[0]).toMatchObject({ state: "failed", failureReason: "Pool is preparing" }));
    queue.retry(key);
    expect(queue.pendingInputs()[0]).not.toHaveProperty("failureReason");
  });

  it("dispatches another bot while the first bot is pending", () => {
    const { queue, calls } = setup();
    queue.submit("A1", bot);
    queue.submit("B1", otherBot);
    expect(calls.map((call) => call.text)).toEqual(["A1", "B1"]);
    expect(queue.pendingInputs().map((entry) => entry.state)).toEqual(["sending", "sending"]);
  });

  it("sends a message addressed to another bot from this chat and shows it pending in that bot's chat", () => {
    const { queue, calls } = setup();
    const routeTo = { botId: "shuffle", threadId: "t-shuffle" };
    queue.submit("to shuffle", bot, [], undefined, undefined, routeTo);
    expect(calls).toEqual([expect.objectContaining({ text: "to shuffle", bot, routeTo })]);
    expect(queue.pendingInputs()).toEqual([expect.objectContaining({ text: "to shuffle", threadId: "t-shuffle" })]);
    // A routed message is never a task's answer.
    expect(() => queue.submit("x", bot, [], ChannelTaskId.make("task"), undefined, routeTo)).toThrow();
  });

  it("treats the same thread in different environments as separate conversations", () => {
    const { queue, calls } = setup();
    queue.submit("A1", bot);
    queue.submit("B1", { ...bot, environmentId: EnvironmentId.make("other-env") });
    expect(calls.map((call) => call.text)).toEqual(["A1", "B1"]);
  });

  it("places a retry after messages already queued for that bot", async () => {
    const { queue, calls } = setup();
    const key = queue.submit("A1", bot);
    calls[0]!.reply.reject(new Error("offline"));
    await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
    queue.submit("A2", bot);
    queue.submit("A3", bot);
    queue.retry(key);
    calls[1]!.reply.resolve({ requestKey: "a2" });
    await vi.waitFor(() => expect(calls.map((call) => call.text)).toEqual(["A1", "A2", "A3"]));
    calls[2]!.reply.resolve({ requestKey: "a3" });
    await vi.waitFor(() => expect(calls.map((call) => call.text)).toEqual(["A1", "A2", "A3", "A1"]));
  });

  it("keeps FIFO per bot while another bot sends concurrently", async () => {
    const { queue, calls } = setup();
    queue.submit("A1", bot);
    queue.submit("A2", bot);
    queue.submit("B1", otherBot);
    queue.submit("A3", bot);
    expect(calls.map((call) => call.text)).toEqual(["A1", "B1"]);
    expect(queue.pendingInputs().map((entry) => entry.text)).toEqual(["A1", "A2", "B1", "A3"]);
    calls[0]!.reply.resolve({ requestKey: "a1" });
    await vi.waitFor(() => expect(calls.map((call) => call.text)).toEqual(["A1", "B1", "A2"]));
    calls[2]!.reply.resolve({ requestKey: "a2" });
    await vi.waitFor(() =>
      expect(calls.map((call) => call.text)).toEqual(["A1", "B1", "A2", "A3"]),
    );
  });

  it("isolates blocked bots and retries under the same key while another bot is pending", () => {
    let allowed = false;
    const { queue, calls } = setup((target) => target.threadId !== bot.threadId || allowed);
    const key = queue.submit("A1", bot);
    queue.submit("B1", otherBot);
    expect(queue.pendingInputs().map((entry) => entry.state)).toEqual(["failed", "sending"]);
    allowed = true;
    queue.retry(key);
    expect(calls.map((call) => [call.text, call.clientKey])).toEqual([
      ["B1", "key-2"],
      ["A1", key],
    ]);
  });
  it("keeps task and question attribution in the pending row and every retry", async () => {
    const attempt = deferred<{ requestKey: string }>();
    const failed = deferred<void>();
    const sent: Array<[string | undefined, string | undefined]> = [];
    const taskId = ChannelTaskId.make("task-1");
    const questionId = ChannelQuestionId.make("question-1");
    const queue = createGoatBotSendQueue({
      send: (message) => {
        sent.push([message.taskId, message.questionId]);
        return sent.length === 1 ? attempt.promise : Promise.resolve({ requestKey: "input" });
      },
      canDispatch: () => true,
      onChange: () => {
        if (queue.pendingInputs()[0]?.state === "failed") failed.resolve();
      },
      makeKey: () => "key",
    });
    queue.submit("hello", bot, [], taskId, questionId);
    expect(queue.pendingInputs()[0]?.taskId).toBe(taskId);
    expect(queue.pendingInputs()[0]?.questionId).toBe(questionId);
    attempt.reject(new Error("offline"));
    await failed.promise;
    queue.retry("key");
    expect(sent).toEqual([
      [taskId, questionId],
      [taskId, questionId],
    ]);
  });
  it("does not send queued messages or restore rows after disposal during an in-flight send", async () => {
    const first = deferred<{ requestKey: string }>();
    const finished = deferred<void>();
    const sent: string[] = [];
    const forgotten: string[] = [];
    let disposed = false;
    let key = 0;
    const queue = createGoatBotSendQueue({
      makeKey: () => `key-${++key}`,
      canDispatch: () => true,
      send: ({ text }) => {
        sent.push(text);
        return first.promise;
      },
      onForget: (clientKey) => {
        forgotten.push(clientKey);
      },
      onChange: () => {
        if (disposed) finished.resolve();
      },
    });
    queue.submit("first", bot);
    queue.submit("second", bot);
    queue.dispose();
    disposed = true;
    first.resolve({ requestKey: "accepted" });
    await finished.promise;
    expect(sent).toEqual(["first"]);
    expect(forgotten).toEqual(["key-1", "key-2"]);
    expect(queue.pendingInputs()).toEqual([]);
  });
  it("shows the re-attach instruction after an expired upload rejection (#2388)", async () => {
    const failed = deferred<void>();
    const queue = createGoatBotSendQueue({
      send: async () => {
        throw { attachmentProblem: "expired" };
      },
      canDispatch: () => true,
      onChange: () => {
        if (queue.pendingInputs()[0]?.state === "failed") failed.resolve();
      },
      makeKey: () => "expired",
    });
    queue.submit("file", bot);
    await failed.promise;
    expect(queue.pendingInputs()[0]?.rejectionReason).toContain("re-attach");
  });
  it("discards only a failed message without changing other messages (#2388)", () => {
    const { queue } = setup(() => false);
    const first = queue.submit("first", bot);
    const second = queue.submit("second", bot);
    queue.discard(first);
    expect(queue.pendingInputs().map((entry) => entry.clientKey)).toEqual([second]);
  });

  it("sends in order, one at a time, while still taking new messages", async () => {
    const { queue, calls } = setup();
    queue.submit("first", bot);
    queue.submit("second", bot);
    expect(calls.map((call) => call.text)).toEqual(["first"]);
    expect(queue.pendingInputs().map((entry) => entry.state)).toEqual(["sending", "queued"]);
    calls[0]!.reply.resolve({ requestKey: "in-1" });
    await vi.waitFor(() => expect(calls.map((call) => call.text)).toEqual(["first", "second"]));
  });

  it("retries a failed message under the same key, once", async () => {
    const { queue, calls } = setup();
    const key = queue.submit("hello", bot);
    calls[0]!.reply.reject(new Error("socket closed"));
    await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
    queue.retry(key);
    queue.retry(key);
    expect(calls.map((call) => call.clientKey)).toEqual([key, key]);
    calls[1]!.reply.resolve({ requestKey: "in-1" });
    await vi.waitFor(() =>
      expect(queue.pendingInputs()[0]).toMatchObject({ clientKey: key, requestKey: "in-1" }),
    );
  });

  it("stops and marks waiting messages unsent when sending is no longer allowed", async () => {
    let allowed = true;
    const { queue, calls } = setup(() => allowed);
    queue.submit("first", bot);
    queue.submit("second", bot);
    allowed = false;
    calls[0]!.reply.resolve({ requestKey: "in-1" });
    await vi.waitFor(() => expect(queue.pendingInputs()[1]?.state).toBe("failed"));
    expect(calls).toHaveLength(1);
    expect(queue.pendingInputs().map((entry) => [entry.text, entry.state])).toEqual([
      ["first", "accepted"],
      ["second", "failed"],
    ]);
  });

  it("forgets accepted messages once the server shows them", async () => {
    const { queue, calls } = setup();
    queue.submit("hello", bot);
    calls[0]!.reply.resolve({ requestKey: "in-1" });
    await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("accepted"));
    queue.acknowledge(new Set(["in-1"]));
    expect(queue.pendingInputs()).toEqual([]);
  });
});

it("keeps the submit-time bot and receivedAt through a failed attempt and retry", async () => {
  let clock = "2026-10-12T12:00:00Z";
  const calls: Array<{
    clientKey: string;
    text: string;
    attachments: ReadonlyArray<unknown>;
    receivedAt: string;
    bot: typeof bot;
  }> = [];
  const attempt = deferred<{ requestKey: string }>();
  const queue = createGoatBotSendQueue({
    send: async (message) => {
      calls.push(message);
      return calls.length === 1 ? attempt.promise : { requestKey: "input" };
    },
    canDispatch: () => true,
    onChange: () => {},
    now: () => clock,
    makeKey: () => "fixed-key",
  });
  const selected = { ...bot };
  queue.submit("original", selected);
  selected.threadId = ThreadId.make("different-bot");
  clock = "2026-10-12T13:00:00Z";
  attempt.reject(new Error("connection lost"));
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
  queue.retry("fixed-key");
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("accepted"));
  expect(calls).toEqual([
    {
      clientKey: "fixed-key",
      text: "original",
      attachments: [],
      receivedAt: "2026-10-12T12:00:00Z",
      bot,
    },
    {
      clientKey: "fixed-key",
      text: "original",
      attachments: [],
      receivedAt: "2026-10-12T12:00:00Z",
      bot,
    },
  ]);
  expect(queue.pendingInputs()[0]?.state).toBe("accepted");
});

it("remembers projected input IDs before the receipt and removes the accepted entry when it arrives", async () => {
  const { queue, calls } = setup();
  queue.submit("hello", bot);
  queue.acknowledge(new Set(["input-id"]));
  calls[0]!.reply.resolve({ requestKey: "input-id" });
  await vi.waitFor(() => expect(queue.pendingInputs()).toEqual([]));
});

it("removes a projected client key even when the receipt is lost and never retries it", async () => {
  const { queue, calls, changed } = setup();
  const key = queue.submit("hello", bot);
  queue.acknowledge(new Set([key]));
  const changes = changed.mock.calls.length;
  calls[0]!.reply.reject(new Error("lost receipt"));
  await vi.waitFor(() => expect(changed).toHaveBeenCalledTimes(changes + 1));
  queue.retry(key);
  expect(queue.pendingInputs()).toEqual([]);
  expect(calls).toHaveLength(1);
});

it("does not hold later messages after failure and sends a retry at retry time", async () => {
  const { queue, calls } = setup();
  const key = queue.submit("first", bot);
  queue.submit("second", bot);
  calls[0]!.reply.reject(new Error("offline"));
  await vi.waitFor(() => expect(calls).toHaveLength(2));
  calls[1]!.reply.resolve({ requestKey: "input-2" });
  await vi.waitFor(() => expect(queue.pendingInputs()[1]?.state).toBe("accepted"));
  queue.retry(key);
  expect(calls.map((call) => call.text)).toEqual(["first", "second", "first"]);
  calls[2]!.reply.resolve({ requestKey: "input-1" });
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("accepted"));
});

it("never retries a final rejected input even through the queue API", async () => {
  const queue = createGoatBotSendQueue({
    send: async () => ({ requestKey: "rejected", rejected: "Account is not linked" }),
    canDispatch: () => true,
    onChange: () => {},
    makeKey: () => "key",
  });
  queue.submit("hello", bot);
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
  expect(queue.pendingInputs()[0]).toMatchObject({
    state: "failed",
    rejectionReason: "Account is not linked",
  });
  queue.retry("key");
  expect(queue.pendingInputs()[0]?.state).toBe("failed");
});

it("sends a message's files on every attempt and names them while it is pending", async () => {
  const sent: Array<ReadonlyArray<string>> = [];
  const attempt = deferred<{ requestKey: string }>();
  const queue = createGoatBotSendQueue({
    send: async (message) => {
      sent.push(message.attachments.map((file) => file.name));
      return sent.length === 1 ? attempt.promise : { requestKey: "input" };
    },
    canDispatch: () => true,
    onChange: () => {},
    makeKey: () => "key",
    now: () => "2026-10-12T12:00:00Z",
  });
  const photo = { id: "draft-1", type: "image", name: "photo.png", uri: "file:///photo.png" };
  queue.submit("", bot, [photo]);
  expect(queue.pendingInputs()[0]?.attachments).toEqual([
    { id: "draft-1", type: "image", name: "photo.png" },
  ]);
  attempt.reject(new Error("socket closed"));
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
  queue.retry("key");
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("accepted"));
  expect(sent).toEqual([["photo.png"], ["photo.png"]]);
});

it("fails only the messages for a bot that cannot take them; others still send (member bots)", async () => {
  const member = { environmentId: EnvironmentId.make("env"), threadId: ThreadId.make("member") };
  const sent: string[] = [];
  let key = 0;
  const queue = createGoatBotSendQueue({
    send: ({ text }) => {
      sent.push(text);
      return Promise.resolve({ requestKey: `input-${text}` });
    },
    canDispatch: (target) => target.threadId !== member.threadId,
    onChange: () => undefined,
    makeKey: () => `key-${++key}`,
  });
  queue.submit("to deleted member", member);
  queue.submit("to main", bot);
  await vi.waitFor(() => expect(queue.pendingInputs()[1]?.state).toBe("accepted"));
  expect(sent).toEqual(["to main"]);
  expect(queue.pendingInputs().map(({ text, state, threadId }) => [text, state, threadId])).toEqual(
    [
      ["to deleted member", "failed", "member"],
      ["to main", "accepted", "bot"],
    ],
  );
});

it("records deliverableProblem as a permanent rejectionReason and refuses retry (#5823)", async () => {
  let attempts = 0;
  const failed = deferred<void>();
  const queue = createGoatBotSendQueue({
    send: async () => {
      attempts += 1;
      throw {
        _tag: "ChannelGatewayError",
        reason: "delivery_failed",
        deliveryOutcome: "not_sent",
        deliverableProblem: "message is larger than 64 KB",
      };
    },
    canDispatch: () => true,
    onChange: () => {
      if (queue.pendingInputs()[0]?.state === "failed") failed.resolve();
    },
    makeKey: () => "too-large",
  });
  queue.submit("x".repeat(70_000), bot);
  await failed.promise;
  expect(queue.pendingInputs()[0]).toMatchObject({
    state: "failed",
    rejectionReason: "message is larger than 64 KB",
  });
  queue.retry("too-large");
  expect(attempts).toBe(1);
  expect(queue.pendingInputs()[0]?.state).toBe("failed");
});

it("keeps unknown-outcome delivery_failed retryable when no deliverableProblem is present (#5823)", async () => {
  let attempts = 0;
  const failed = deferred<void>();
  const queue = createGoatBotSendQueue({
    send: async () => {
      attempts += 1;
      if (attempts === 1) {
        throw {
          _tag: "ChannelGatewayError",
          reason: "delivery_failed",
          deliveryOutcome: "unknown",
        };
      }
      return { requestKey: "in-retry-ok" };
    },
    canDispatch: () => true,
    onChange: () => {
      if (queue.pendingInputs()[0]?.state === "failed") failed.resolve();
    },
    makeKey: () => "unknown-key",
  });
  queue.submit("hello", bot);
  await failed.promise;
  expect(queue.pendingInputs()[0]?.rejectionReason).toBeUndefined();
  queue.retry("unknown-key");
  await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("accepted"));
  expect(attempts).toBe(2);
});

describe("durable outbox (Part 7-02, H-36)", () => {
  it("holds a message the bot cannot take and sends it by itself on resume, same key, in order", async () => {
    let online = false;
    const { queue, calls } = setup(() => online);
    const first = queue.submit("A1", bot);
    queue.submit("A2", bot);
    expect(calls).toEqual([]);
    expect(queue.pendingInputs().map((entry) => [entry.state, entry.waitingForConnection])).toEqual([
      ["failed", true],
      ["failed", true],
    ]);
    online = true;
    queue.resume();
    expect(calls.map((call) => [call.clientKey, call.text])).toEqual([[first, "A1"]]);
    calls[0]!.reply.resolve({ requestKey: "input-1" });
    await vi.waitFor(() => expect(calls.map((call) => call.text)).toEqual(["A1", "A2"]));
    expect(queue.pendingInputs()[1]?.waitingForConnection).toBeUndefined();
  });

  it("never resends by itself a message whose attempt failed with an unknown outcome", async () => {
    const { queue, calls } = setup();
    queue.submit("A1", bot);
    calls[0]!.reply.reject(new Error("connection lost"));
    await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
    expect(queue.pendingInputs()[0]?.waitingForConnection).toBeUndefined();
    queue.resume();
    expect(calls).toHaveLength(1);
  });

  it("saves a new message before its first attempt and stores in-flight sends as failed", async () => {
    const saves: Array<ReadonlyArray<{ clientKey: string; status: string }>> = [];
    const saved = deferred<void>();
    const sent: string[] = [];
    let key = 0;
    const queue = createGoatBotSendQueue({
      send: ({ text }) => {
        sent.push(text);
        return new Promise(() => undefined);
      },
      canDispatch: () => true,
      onChange: () => undefined,
      makeKey: () => `key-${++key}`,
      persist: (records) => {
        saves.push(records.map(({ clientKey, status }) => ({ clientKey, status })));
        return saves.length === 1 ? saved.promise : Promise.resolve();
      },
    });
    queue.submit("A1", bot);
    await Promise.resolve();
    await Promise.resolve();
    expect(sent).toEqual([]);
    expect(saves[0]).toEqual([{ clientKey: "key-1", status: "waiting" }]);
    saved.resolve();
    await vi.waitFor(() => expect(sent).toEqual(["A1"]));
    await vi.waitFor(() =>
      expect(saves.at(-1)).toEqual([{ clientKey: "key-1", status: "failed" }]),
    );
  });

  it("starts an attempt only once it is saved as attempted, so a restart never resends it by itself", async () => {
    const saves: Array<ReadonlyArray<string>> = [];
    const gates: Array<ReturnType<typeof deferred<void>>> = [];
    const sent: string[] = [];
    const queue = createGoatBotSendQueue({
      send: ({ text }) => {
        sent.push(text);
        return new Promise(() => undefined);
      },
      canDispatch: () => true,
      onChange: () => undefined,
      makeKey: () => "key-1",
      persist: (records) => {
        saves.push(records.map(({ status }) => status));
        const gate = deferred<void>();
        gates.push(gate);
        return gate.promise;
      },
    });
    queue.submit("A1", bot);
    await vi.waitFor(() => expect(saves).toEqual([["waiting"]]));
    gates[0]!.resolve();
    await vi.waitFor(() => expect(saves).toEqual([["waiting"], ["failed"]]));
    await Promise.resolve();
    expect(sent).toEqual([]);
    gates[1]!.resolve();
    await vi.waitFor(() => expect(sent).toEqual(["A1"]));
  });

  it("does not send while the disk still says the message waits, and offers Retry instead", async () => {
    let calls = 0;
    const sent: string[] = [];
    const queue = createGoatBotSendQueue({
      send: ({ text }) => {
        sent.push(text);
        return new Promise(() => undefined);
      },
      canDispatch: () => true,
      onChange: () => undefined,
      makeKey: () => "key-1",
      // The first save (waiting) lands; the one marking the attempt fails.
      persist: () => (++calls === 1 ? Promise.resolve() : Promise.reject(new Error("disk full"))),
    });
    queue.submit("A1", bot);
    await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("failed"));
    expect(sent).toEqual([]);
    expect(queue.pendingInputs()[0]?.waitingForConnection).toBeUndefined();
    expect(queue.pendingInputs()[0]?.rejectionReason).toBeUndefined();
    queue.dispose();
  });

  it("saves again with backoff after a failed save, so a message kept offline is saved once storage works", async () => {
    vi.useFakeTimers();
    try {
      let fail = true;
      const saved: Array<ReadonlyArray<string>> = [];
      const queue = createGoatBotSendQueue({
        send: () => new Promise(() => undefined),
        canDispatch: () => false,
        onChange: () => undefined,
        makeKey: () => "key-1",
        persist: async (records) => {
          if (fail) throw new Error("storage unavailable");
          saved.push(records.map(({ clientKey }) => clientKey));
        },
      });
      queue.submit("offline", bot);
      await vi.advanceTimersByTimeAsync(0);
      expect(saved).toEqual([]);
      fail = false;
      await vi.advanceTimersByTimeAsync(1_000);
      expect(saved.at(-1)).toEqual(["key-1"]);
      queue.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it("still sends when every save fails (nothing on disk to send it twice)", async () => {
    const sent: string[] = [];
    const queue = createGoatBotSendQueue({
      send: ({ text }) => {
        sent.push(text);
        return Promise.resolve({ requestKey: "input-1" });
      },
      canDispatch: () => true,
      onChange: () => undefined,
      makeKey: () => "key-1",
      persist: () => Promise.reject(new Error("disk full")),
    });
    queue.submit("A1", bot);
    await vi.waitFor(() => expect(sent).toEqual(["A1"]));
  });

  it("restores kept messages by status and skips keys already held, accepted or shown", async () => {
    const { queue, calls } = setup();
    const live = queue.submit("live", bot);
    calls[0]!.reply.resolve({ requestKey: "input-live" });
    await vi.waitFor(() => expect(queue.pendingInputs()[0]?.state).toBe("accepted"));
    queue.acknowledge(new Set(["shown"]));
    const base = { attachments: [], createdAt: "2026-12-13T00:00:00Z", bot };
    queue.restore([
      { ...base, clientKey: "w", text: "waiting", status: "waiting" },
      { ...base, clientKey: "f", text: "unknown", status: "failed" },
      { ...base, clientKey: "r", text: "refused", status: "rejected", rejectionReason: "too big" },
      { ...base, clientKey: live, text: "live again", status: "waiting" },
      { ...base, clientKey: "shown", text: "shown", status: "waiting" },
    ]);
    expect(
      queue
        .pendingInputs()
        .map((entry) => [entry.clientKey, entry.state, entry.waitingForConnection ?? false, entry.rejectionReason ?? null]),
    ).toEqual([
      ["w", "failed", true, null],
      ["f", "failed", false, null],
      ["r", "failed", false, "too big"],
      [live, "accepted", false, null],
    ]);
    queue.resume();
    expect(calls.map((call) => call.text)).toEqual(["live", "waiting"]);
  });

  it("keeps a restored message addressed to another bot going to that bot (#5890)", () => {
    const { queue, calls } = setup();
    queue.restore([
      {
        clientKey: "routed",
        text: "for scout",
        attachments: [],
        createdAt: "2026-12-13T00:00:00Z",
        bot,
        routeTo: { botId: "scout", threadId: "scout-thread" },
        status: "waiting",
      },
    ]);
    expect(queue.pendingInputs()[0]?.threadId).toBe("scout-thread");
    queue.resume();
    expect(calls[0]).toMatchObject({ clientKey: "routed", routeTo: { botId: "scout", threadId: "scout-thread" } });
  });

  it("writes nothing after dispose", async () => {
    const persist = vi.fn(() => Promise.resolve());
    const queue = createGoatBotSendQueue({
      send: () => new Promise(() => undefined),
      canDispatch: () => false,
      onChange: () => undefined,
      makeKey: () => "key-1",
      persist,
    });
    queue.submit("A1", bot);
    await vi.waitFor(() => expect(persist).toHaveBeenCalled());
    const calls = persist.mock.calls.length;
    queue.dispose();
    queue.restore([
      { clientKey: "x", text: "x", attachments: [], createdAt: "2026-12-13T00:00:00Z", bot, status: "waiting" },
    ]);
    await Promise.resolve();
    expect(persist.mock.calls.length).toBe(calls);
    expect(queue.pendingInputs()).toEqual([]);
  });
});
