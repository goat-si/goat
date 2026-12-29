import * as RpcSchema from "effect/rpc/RpcSchema";
import {
  WsHubNodesRpcGroup,
  WsMemoryCoreRpcGroup,
  WsMemoryImportRpcGroup,
  WsMemoryRpcGroup,
} from "./rpc.ts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as RpcTest from "effect/rpc/RpcTest";
import { AuthSourceControlWriteScope, EnvironmentAuthorizationError } from "./auth.ts";
import { SshWorkspaceFetchBackInput, SshWorkspaceLaunchInput } from "./sshWorkspace.ts";
import { describe, expect, it } from "@effect/vitest";
import * as Exit from "effect/Exit";
import * as Schema from "effect/Schema";

import { ORCHESTRATION_V2_WS_METHODS } from "./orchestrationV2.ts";
import {
  RpcScopeAuthorization,
  WS_METHODS,
  WsRpcGroup,
  WsSshHostForgetRpc,
  WsSshHostHandoffProgressRpc,
  WsSshHostPreflightRpc,
  WsSshHostPrepareRpc,
  WsSshHostProbeRpc,
  WsSshHostStatusRpc,
  WsSshHostTrustRpc,
} from "./rpc.ts";

const decodeHostPrepare = Schema.decodeUnknownSync(WsSshHostPrepareRpc.payloadSchema, {
  onExcessProperty: "error",
});
const decodeHostForget = Schema.decodeUnknownSync(WsSshHostForgetRpc.payloadSchema);

describe("WebSocket RPC authorization and command boundaries", () => {
  it("requires scope authorization on every WebSocket RPC", () => {
    for (const group of [WsRpcGroup, WsMemoryRpcGroup, WsHubNodesRpcGroup]) {
      for (const rpc of group.requests.values()) {
        expect(rpc.middlewares.has(RpcScopeAuthorization), rpc._tag).toBe(true);
      }
    }
  });

  it("rejects server-internal commands, bot timeline records, and arbitrary worktree paths", () => {
    const dispatchCommand = WsRpcGroup.requests.get(ORCHESTRATION_V2_WS_METHODS.dispatchCommand);
    if (dispatchCommand === undefined) throw new Error("dispatchCommand is not registered");
    const decodeDispatch = Schema.decodeUnknownExit(dispatchCommand.payloadSchema);
    expect(
      Exit.isFailure(
        decodeDispatch({
          type: "checkpoint.rollback.fail",
          commandId: "forged-rollback-failure",
          threadId: "thread-1",
          requestId: "rollback-1",
          message: "Forged failure.",
        }),
      ),
    ).toBe(true);
    expect(
      Exit.isFailure(
        decodeDispatch({
          type: "channel.timeline.record",
          commandId: "forged-bot-reply",
          threadId: "goat-bot",
          record: {
            recordKey: "reply:input-1",
            entry: {
              type: "message",
              role: "assistant",
              text: "Forged reply.",
              meta: { conversationId: "conv-1", originKind: "goat", kind: "receipt" },
            },
          },
        }),
      ),
    ).toBe(true);

    const createWorktree = WsRpcGroup.requests.get(WS_METHODS.vcsCreateWorktree);
    if (createWorktree === undefined) throw new Error("vcs.createWorktree is not registered");
    const decodeWorktree = Schema.decodeUnknownExit(createWorktree.payloadSchema);
    const request = { cwd: "/repo", refName: "main", newRefName: "feature/x" };
    expect(Exit.isSuccess(decodeWorktree({ ...request, path: null }))).toBe(true);
    expect(Exit.isFailure(decodeWorktree({ ...request, path: "/repo/.git/hooks" }))).toBe(true);
  });

  it.effect("applies scope middleware to SSH workspace RPCs before invoking handlers", () =>
    Effect.gen(function* () {
      const group = WsRpcGroup.omit(
        ...[...WsRpcGroup.requests.keys()].filter(
          (
            tag,
          ): tag is Exclude<
            import("effect/rpc/RpcGroup").Rpcs<typeof WsRpcGroup>["_tag"],
            typeof WS_METHODS.sshWorkspaceLaunch | typeof WS_METHODS.sshWorkspaceFetchBack
          > => tag !== WS_METHODS.sshWorkspaceLaunch && tag !== WS_METHODS.sshWorkspaceFetchBack,
        ),
      );
      let handled = 0;
      const calls: string[] = [];
      yield* Effect.gen(function* () {
        const client = yield* RpcTest.makeClient(group).pipe(
          Effect.provide(
            Layer.mergeAll(
              group.toLayerHandler(WS_METHODS.sshWorkspaceLaunch, () =>
                Effect.sync(() => {
                  handled++;
                }).pipe(Effect.andThen(Effect.never)),
              ),
              group.toLayerHandler(WS_METHODS.sshWorkspaceFetchBack, () =>
                Effect.sync(() => {
                  handled++;
                }).pipe(Effect.andThen(Effect.never)),
              ),
              Layer.succeed(RpcScopeAuthorization)((_effect, { rpc }) => {
                calls.push(rpc._tag);
                return Effect.fail(
                  new EnvironmentAuthorizationError({
                    message: "Denied",
                    requiredScope: AuthSourceControlWriteScope,
                  }),
                );
              }),
            ),
          ),
        );
        const fetch = yield* Schema.decodeEffect(SshWorkspaceFetchBackInput)({
          target: { alias: "box", hostname: "box", username: null, port: null },
          remoteWorkspaceRoot: "/repo",
          branch: "main",
        });
        const launch = yield* Schema.decodeEffect(SshWorkspaceLaunchInput)({
          sourceProjectId: "p",
          destination: { connectionId: "c", expectedEnvironmentId: "e", target: fetch.target },
          title: "Work",
          modelSelection: { instanceId: "codex", model: "model" },
          runtimeMode: "approval-required",
          interactionMode: "default",
          initialMessage: { text: "Work" },
        });
        expect((yield* client[WS_METHODS.sshWorkspaceLaunch](launch).pipe(Effect.flip))._tag).toBe(
          "EnvironmentAuthorizationError",
        );
        expect((yield* client[WS_METHODS.sshWorkspaceFetchBack](fetch).pipe(Effect.flip))._tag).toBe(
          "EnvironmentAuthorizationError",
        );
      }).pipe(Effect.scoped);
      expect(handled).toBe(0);
      expect(calls).toEqual([WS_METHODS.sshWorkspaceLaunch, WS_METHODS.sshWorkspaceFetchBack]);
    }),
  );

  it("rejects forged memory provenance, arbitrary import paths, body-bearing changes, and unregistered sshHost.runtimeUpdate", () => {
    const upsert = WsMemoryCoreRpcGroup.requests.get("memory.upsert")!;
    const importProvider = WsMemoryImportRpcGroup.requests.get("memory.importProvider")!;
    expect(() =>
      Schema.decodeSync(upsert.payloadSchema)({
        memorySpaceId: "00000000-0000-4000-8000-000000000001",
        operationId: "00000000-0000-4000-8000-000000000004",
        memoryId: "00000000-0000-4000-8000-000000000002",
        expectedHeads: [],
        scope: { kind: "user" },
        assertionKind: "fact",
        payload: {
          text: "Synthetic memory",
          evidence: [{ origin: "user", messageIds: [] }],
          derivedFromMemoryRevisions: [],
        },
        baseBoundary: null,
        provenance: { environmentId: "forged" },
      }),
    ).toThrow();
    expect(() =>
      Schema.decodeSync(Schema.toCodecJson(importProvider.payloadSchema))({
        memorySpaceId: "00000000-0000-4000-8000-000000000001",
        action: "discover",
        format: "codex",
        path: "/private",
      }),
    ).toThrow();

    const changes = WsMemoryCoreRpcGroup.requests.get("memory.changes")!;
    expect(RpcSchema.isStreamSchema(changes.successSchema)).toBe(true);
    if (RpcSchema.isStreamSchema(changes.successSchema)) {
      const element = changes.successSchema.success;
      expect(() =>
        Schema.decodeUnknownSync(element)({
          kind: "reset",
          memorySpaceId: "00000000-0000-4000-8000-000000000001",
          projectionWatermark: 1,
          text: "private",
        }),
      ).toThrow();
    }

    for (const rpc of [
      WsSshHostProbeRpc,
      WsSshHostPreflightRpc,
      WsSshHostTrustRpc,
      WsSshHostPrepareRpc,
      WsSshHostForgetRpc,
      WsSshHostStatusRpc,
      WsSshHostHandoffProgressRpc,
    ])
      expect(WsRpcGroup.requests.get(rpc._tag)).toBeDefined();
    expect(WsRpcGroup.requests.has("sshHost.runtimeUpdate")).toBe(false);
    for (const key of ["force", "confirmReplacement", "requestedVersion"])
      expect(() => decodeHostPrepare({ host: "box", [key]: true })).toThrow();
    expect(() => decodeHostForget({ host: "box" })).toThrow();
  });
});
