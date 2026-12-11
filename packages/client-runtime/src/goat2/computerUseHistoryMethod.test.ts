import { describe, expect, it } from "@effect/vitest";
import { ComputerUseHistoryError, ThreadId, WS_METHODS } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { readGoat2ComputerUseHistory } from "./computerUseHistoryMethod.ts";
import { encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

describe("readGoat2ComputerUseHistory (C-P0-4)", () => {
  it("is registered on goat2Methods under WS_METHODS.computerUseHistory", () => {
    expect(typeof goat2Methods[WS_METHODS.computerUseHistory]).toBe("function");
  });

  it("projects screen_cell and screenRun calls newest-first, paginates via before cursor, and never leaks typed secrets", async () => {
    const host = makeHostDouble({
      read: (frame) => {
        if (frame.type !== "read_page") return undefined;
        if (frame.before > 10) {
          return {
            type: "page",
            reqId: frame.reqId,
            threadId: frame.threadId,
            hasMore: true,
            lines: [
              {
                v: 1,
                seq: 8,
                at: "2026-12-06T10:00:08.000Z",
                type: "item.completed",
                item: {
                  id: "item-cell-8",
                  threadId: frame.threadId,
                  runId: "run-1",
                  ordinal: 1,
                  status: "completed",
                  title: "Open docs",
                  startedAt: "2026-12-06T10:00:07.000Z",
                  completedAt: "2026-12-06T10:00:08.000Z",
                  updatedAt: "2026-12-06T10:00:08.000Z",
                  type: "screen_cell",
                  cellStatus: "completed",
                  action: "open",
                  engine: "chromium",
                  durationMs: 42,
                  images: [],
                },
              },
              {
                v: 1,
                seq: 11,
                at: "2026-12-06T10:00:11.000Z",
                type: "item.completed",
                item: {
                  id: "item-dyn-11",
                  threadId: frame.threadId,
                  runId: "run-1",
                  ordinal: 2,
                  status: "completed",
                  title: "Submit form",
                  startedAt: "2026-12-06T10:00:10.000Z",
                  completedAt: "2026-12-06T10:00:11.000Z",
                  updatedAt: "2026-12-06T10:00:11.000Z",
                  type: "dynamic_tool",
                  toolName: "goat_screen_run",
                  input: { code: "await screen.type('super-secret-password')" },
                  output: {
                    screenRun: {
                      title: "Submit form",
                      status: "failed",
                      calls: [
                        {
                          method: "type_text",
                          verb: "type",
                          subject: { kind: "app", label: "Safari", bundleId: "com.apple.Safari" },
                          outcome: "ok",
                          durationMs: 12,
                        },
                        {
                          method: "click",
                          verb: "click",
                          subject: { kind: "tab", label: "example.com", tabId: "tab-1" },
                          outcome: "refused",
                          errorCode: "target_busy",
                          durationMs: 9,
                        },
                      ],
                    },
                  },
                },
              },
            ],
          } as never;
        }
        return {
          type: "page",
          reqId: frame.reqId,
          threadId: frame.threadId,
          hasMore: false,
          lines: [
            {
              v: 1,
              seq: 3,
              at: "2026-12-06T10:00:03.000Z",
              type: "item.completed",
              item: {
                id: "item-cua-3",
                threadId: frame.threadId,
                runId: "run-1",
                ordinal: 0,
                status: "completed",
                title: "Click button",
                startedAt: null,
                completedAt: "2026-12-06T10:00:03.000Z",
                updatedAt: "2026-12-06T10:00:03.000Z",
                type: "dynamic_tool",
                toolName: "cua-driver.click",
                input: { appName: "Notes", bundleId: "com.apple.Notes", text: "never-leak" },
                output: {},
              },
            },
          ],
        } as never;
      },
    });

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const page1 = yield* readGoat2ComputerUseHistory(wire, {
            threadId: ThreadId.make("thread-1"),
            limit: 3,
          });
          const page2 = yield* readGoat2ComputerUseHistory(wire, {
            threadId: ThreadId.make("thread-1"),
            limit: 3,
            before: page1.nextCursor ?? undefined,
          });
          return { page1, page2 };
        }),
      ),
    );

    expect(result.page1.entries).toHaveLength(3);
    expect(result.page1.entries[0]).toMatchObject({
      targetKind: "tab",
      tabHost: "example.com",
      method: "click",
      verdict: "refused",
      refusalCode: "target_busy",
      typedText: null,
      typedLength: null,
    });
    expect(result.page1.entries[1]).toMatchObject({
      targetKind: "app",
      appName: "Safari",
      appId: "com.apple.Safari",
      method: "type_text",
      verdict: "sent",
      typedText: null,
      typedLength: null,
    });
    expect(result.page1.entries[2]).toMatchObject({
      targetKind: "tab",
      tabHost: "Open docs",
      method: "open",
      verdict: "sent",
      orderSeq: 8,
    });
    expect(result.page1.nextCursor).toMatchObject({ orderSeq: 8, id: 8 });
    expect(JSON.stringify(result.page1)).not.toContain("super-secret-password");

    expect(result.page2.entries).toHaveLength(1);
    expect(result.page2.entries[0]).toMatchObject({
      targetKind: "app",
      appName: "Notes",
      appId: "com.apple.Notes",
      method: "cua-driver.click",
      verdict: "sent",
      typedText: null,
    });
    expect(result.page2.nextCursor).toBeNull();
    expect(JSON.stringify(result.page2)).not.toContain("never-leak");
  });

  it("forwards remote thread read_page with machine and maps read errors into ComputerUseHistoryError", async () => {
    const host = makeHostDouble({
      read: (frame) =>
        frame.type === "read_page"
          ? ({ type: "error", reqId: frame.reqId, code: "store_error", message: "boom" } as never)
          : undefined,
    });

    const error = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          rememberRemoteMachine(wire, { nodeId: "peer-mac", name: "Studio" });
          const remoteTid = ThreadId.make(encodeRemoteMachineThreadId("peer-mac", "t-remote"));
          return yield* Effect.flip(readGoat2ComputerUseHistory(wire, { threadId: remoteTid }));
        }),
      ),
    );

    expect(error).toBeInstanceOf(ComputerUseHistoryError);
    expect(error.message).toContain("boom");
    expect(host.sent.find((f) => f.type === "read_page")).toMatchObject({
      threadId: "t-remote",
      machine: { nodeId: "peer-mac", name: "Studio" },
    });
  });
});
