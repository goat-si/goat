import { describe, expect, it } from "@effect/vitest";
import {
  CommandId,
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  ProjectId,
  ProviderInstanceId,
  WS_METHODS,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type * as Socket from "effect/socket/Socket";
import * as crypto from "node:crypto";
import * as http from "node:http";
import type { Duplex } from "node:stream";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import type { ClientFrame } from "./frames.ts";
import { readPhoneHello } from "@goat2/client/phone-hello";
import { makeGoat2RpcSession } from "./session.ts";

const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

function encodeTextFrame(text: string): Buffer {
  const payload = Buffer.from(text, "utf8");
  const header =
    payload.length < 126
      ? Buffer.from([0x81, payload.length])
      : payload.length < 65536
        ? Buffer.from([0x81, 126, (payload.length >> 8) & 0xff, payload.length & 0xff])
        : (() => {
            const buf = Buffer.alloc(10);
            buf[0] = 0x81;
            buf[1] = 127;
            buf.writeBigUInt64BE(BigInt(payload.length), 2);
            return buf;
          })();
  return Buffer.concat([header, payload]);
}

function encodeCloseFrame(): Buffer {
  return Buffer.from([0x88, 0x00]);
}

function decodeClientFrames(buffer: Buffer): { readonly messages: string[]; readonly rest: Buffer } {
  const messages: string[] = [];
  let offset = 0;
  while (offset + 2 <= buffer.length) {
    const first = buffer[offset]!;
    const second = buffer[offset + 1]!;
    const opcode = first & 0x0f;
    const masked = (second & 0x80) !== 0;
    let length = second & 0x7f;
    let cursor = offset + 2;
    if (length === 126) {
      if (cursor + 2 > buffer.length) break;
      length = buffer.readUInt16BE(cursor);
      cursor += 2;
    } else if (length === 127) {
      if (cursor + 8 > buffer.length) break;
      length = Number(buffer.readBigUInt64BE(cursor));
      cursor += 8;
    }
    const maskLen = masked ? 4 : 0;
    if (cursor + maskLen + length > buffer.length) break;
    const mask = masked ? buffer.subarray(cursor, cursor + 4) : null;
    cursor += maskLen;
    const payload = Buffer.from(buffer.subarray(cursor, cursor + length));
    if (mask) {
      for (let i = 0; i < payload.length; i++) payload[i] = payload[i]! ^ mask[i % 4]!;
    }
    if (opcode === 0x01) messages.push(payload.toString("utf8"));
    offset = cursor + length;
  }
  return { messages, rest: buffer.subarray(offset) };
}

interface LoopbackHostServer {
  readonly url: string;
  readonly received: ClientFrame[];
  readonly close: () => Promise<void>;
}

async function startLoopbackGoat2Host(): Promise<LoopbackHostServer> {
  const received: ClientFrame[] = [];
  const sockets = new Set<Duplex>();
  let nextThreadNum = 1;
  const createdThreads = new Map<string, { readonly title: string; readonly projectId: string | null; readonly cwd: string }>();

  const server = http.createServer((_req, res) => {
    res.writeHead(426);
    res.end();
  });

  server.on("upgrade", (req, socket) => {
    const key = req.headers["sec-websocket-key"];
    if (typeof key !== "string") {
      socket.destroy();
      return;
    }
    const accept = crypto.createHash("sha1").update(key + WS_GUID).digest("base64");
    socket.write(
      [
        "HTTP/1.1 101 Switching Protocols",
        "Upgrade: websocket",
        "Connection: Upgrade",
        `Sec-WebSocket-Accept: ${accept}`,
        "",
        "",
      ].join("\r\n"),
    );
    sockets.add(socket);
    const sendJson = (frame: unknown) => {
      if (!socket.destroyed) socket.write(encodeTextFrame(JSON.stringify(frame)));
    };

    // Emit phone_hello immediately upon WS upgrade, matching goat2-host phone router.
    sendJson({
      type: "phone_hello",
      environmentId: "mac-studio-e2e",
      label: "Mac Studio E2E",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
      hello: {
        protocolVersion: 1,
        minProtocolVersion: 1,
        capabilities: ["phone"],
        hostVersion: "2.0.0-e2e",
      },
    });

    let pending = Buffer.alloc(0);
    socket.on("data", (chunk: Buffer) => {
      pending = Buffer.concat([pending, chunk]);
      const decoded = decodeClientFrames(pending);
      pending = Buffer.from(decoded.rest);
      for (const raw of decoded.messages) {
        const frame = JSON.parse(raw) as ClientFrame;
        received.push(frame);
        if (frame.type === "subscribe_cards") {
          sendJson({
            type: "cards_caught_up",
            subId: frame.subId,
            cursor: { epoch: 1, seq: 1 },
          });
        } else if (frame.type === "subscribe_projects") {
          sendJson({
            type: "projects",
            subId: frame.subId,
            projects: [
              {
                id: "proj-e2e",
                title: "GOAT 2",
                workspaceRoot: "/repo/goat2",
                defaultModelSelection: null,
                scripts: [],
                createdAt: "2026-12-01T10:00:00.000Z",
                updatedAt: "2026-12-01T10:00:00.000Z",
                deletedAt: null,
              },
            ],
          });
        } else if (frame.type === "subscribe_inbox") {
          sendJson({ type: "inbox", subId: frame.subId, items: [] });
        } else if (frame.type === "start_thread") {
          const threadId = `t-e2e-${nextThreadNum++}`;
          createdThreads.set(threadId, {
            title: frame.title ?? "Untitled",
            projectId: frame.projectId ?? null,
            cwd: frame.cwd ?? "/repo/goat2",
          });
          sendJson({
            type: "command_result",
            reqId: frame.reqId,
            ok: true,
            value: { threadId },
          });
        } else if (frame.type === "subscribe_thread") {
          const meta = createdThreads.get(frame.threadId);
          sendJson({
            type: "thread_event",
            subId: frame.subId,
            threadId: frame.threadId,
            line: {
              v: 1,
              seq: 1,
              at: "2026-12-01T10:00:00.000Z",
              type: "thread.created",
              kind: "user",
              title: meta?.title ?? "Untitled",
              projectId: meta?.projectId ?? null,
              botId: null,
              parent: null,
              engine: {
                providerInstanceId: "codex",
                modelSelection: { instanceId: "codex", model: "gpt-5" },
                runtimeMode: "full-access",
                cwd: meta?.cwd ?? "/repo/goat2",
              },
              followUpMode: "steer",
            },
          });
          sendJson({
            type: "thread_caught_up",
            subId: frame.subId,
            threadId: frame.threadId,
            cursor: { epoch: 1, seq: 1 },
          });
        } else if (frame.type === "workspace_list_entries") {
          sendJson({
            type: "command_result",
            reqId: frame.reqId,
            ok: true,
            value: {
              workspaceListing: {
                entries: [{ path: "Cargo.toml", kind: "file" }],
                truncated: false,
              },
            },
          });
        } else if (frame.type === "search_threads") {
          sendJson({
            type: "command_result",
            reqId: frame.reqId,
            ok: true,
            value: {
              searchThreads: {
                matches: [
                  {
                    threadId: "t-e2e-1",
                    projectId: "proj-e2e",
                    title: "Phone E2E Thread",
                    status: "idle",
                    updatedAt: "2026-12-01T10:00:00.000Z",
                    archived: false,
                    source: "title",
                    snippet: "Phone E2E Thread",
                  },
                ],
                total: 1,
                hasMore: false,
                nextOffset: null,
                truncated: false,
                indexComplete: true,
              },
            },
          });
        }
      }
    });
    socket.on("close", () => sockets.delete(socket));
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("Expected TCP address");
  return {
    url: `ws://127.0.0.1:${address.port}/ws`,
    received,
    close: async () => {
      for (const socket of sockets) {
        try {
          socket.write(encodeCloseFrame());
        } catch {
          // ignore already-closed sockets
        }
        socket.destroy();
      }
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

describe("GOAT 2 phone session real WebSocket E2E", () => {
  it("runs phone_hello -> subscribeShell -> launchThread -> subscribeThread -> workspace & search over loopback WS", async () => {
    const host = await startLoopbackGoat2Host();
    try {
      // 1. Verify readPhoneHello over a real WebSocket before closing.
      const helloSocket = new globalThis.WebSocket(host.url) as unknown as Socket.WebSocketLike;
      const identity = await readPhoneHello(helloSocket, { timeoutMs: 5_000 });
      expect(identity).toEqual({
        environmentId: "mac-studio-e2e",
        label: "Mac Studio E2E",
        phoneId: "abcdefghijklmnopqrstuvwxyz",
      });
      helloSocket.close(1000, "done");

      // 2. Verify full makeGoat2RpcSession over a real WebSocket.
      const target = new Goat2PenConnectionTarget({
        environmentId: EnvironmentId.make("mac-studio-e2e"),
        label: "Mac Studio E2E",
        connectionId: "pen-e2e",
        nodeId: "node-e2e",
        noisePub: "pub",
        relays: [],
        phoneKeyRef: "ref",
      });
      const prepared = {
        environmentId: target.environmentId,
        label: target.label,
        target,
        httpBaseUrl: "http://pen.invalid",
        socketUrl: host.url,
        httpAuthorization: null,
      };

      // Attach listeners immediately while socket opens so phone_hello is never missed.
      const ws = new globalThis.WebSocket(host.url);
      const result = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const session = yield* makeGoat2RpcSession(
              prepared,
              ws as unknown as Socket.WebSocketLike,
              { recordIdentity: false },
            );
            yield* session.ready;
            const config = yield* session.initialConfig;

            const shellItems = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
              Stream.take(2),
              Stream.runCollect,
            );

            const launched = yield* session.client[ORCHESTRATION_V2_WS_METHODS.launchThread]({
              commandId: CommandId.make("cmd-launch-e2e"),
              creationSource: "mobile",
              projectId: ProjectId.make("proj-e2e"),
              title: "Phone E2E Thread",
              modelSelection: {
                instanceId: ProviderInstanceId.make("codex"),
                model: "gpt-5",
              },
              runtimeMode: "full-access",
              interactionMode: "default",
              workspaceStrategy: { type: "root" },
              initialMessage: { text: "Verify E2E flow", attachments: [] },
            });

            const threadItems = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
              threadId: launched.threadId,
            }).pipe(Stream.take(1), Stream.runCollect);

            const entries = yield* session.client[WS_METHODS.projectsListEntries]({
              cwd: "/repo/goat2",
            });
            const searched = yield* session.client[ORCHESTRATION_V2_WS_METHODS.searchThreads]({
              query: "Phone E2E",
            });

            return { config, shellItems, launched, threadItems, entries, searched };
          }),
        ),
      );

      expect(result.config.environment.environmentId).toBe("mac-studio-e2e");
      expect(result.shellItems[0]?.kind).toBe("snapshot");
      expect(result.shellItems[1]?.kind).toBe("synchronized");
      expect(result.launched.threadId).toBe("t-e2e-1");
      expect(result.launched.projection.thread.title).toBe("Phone E2E Thread");
      expect(result.threadItems[0]).toMatchObject({
        kind: "snapshot",
        projection: { thread: { id: "t-e2e-1", title: "Phone E2E Thread" } },
      });
      expect(result.entries).toEqual({
        entries: [{ path: "Cargo.toml", kind: "file" }],
        truncated: false,
      });
      expect(result.searched.matches[0]).toMatchObject({
        threadId: "t-e2e-1",
        projectId: "proj-e2e",
        snippet: "Phone E2E Thread",
      });
      expect(host.received.map((f) => f.type)).toEqual(
        expect.arrayContaining([
          "subscribe_cards",
          "start_thread",
          "subscribe_thread",
          "workspace_list_entries",
          "search_threads",
        ]),
      );
    } finally {
      await host.close();
    }
  });
});
