import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, describe, expect, it } from "@effect/vitest";
import {
  EnvironmentId,
  GoatHostStatusResult,
  ProviderDriverKind,
  ProviderInstanceId,
  ThreadId,
  type HostStatusEntry,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { McpSchema, McpServer } from "effect/ai";

import * as ServerConfig from "../config.ts";
import * as Processes from "../diagnostics/ProcessResourceMonitor.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as PressureNudger from "../fleet/pressure/PressureNudger.ts";
import * as DisposableAttach from "../hub/disposable/DisposableAttach.ts";
import * as HubMembership from "../hub/HubMembership.ts";
import * as HubParity from "../hub/HubParity.ts";
import * as OpenCodexSync from "../hub/OpenCodexSync.ts";
import * as ChildBootstrap from "../opencodex/OpenCodexChildBootstrap.ts";
import * as ChildReady from "../opencodex/OpenCodexChildReady.ts";
import * as Telemetry from "../resourceTelemetry/ResourceTelemetry.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as HostStatusMcpService from "./HostStatusMcpService.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import { McpInvocationContext, type McpInvocationScope } from "./McpInvocationContext.ts";
import * as McpToolAccessTestkit from "./McpToolAccess.testkit.ts";
import { compactHostStatusForBudget } from "./hostStatusBudget.ts";
import { MCP_COMPACT_RESPONSE_MAX_BYTES, MCP_RESPONSE_MAX_BYTES } from "./mcpResponseCap.ts";
import { HostStatusToolkit } from "./toolkits/hostStatus/tools.ts";
import { layer as HostStatusHandlersLayer } from "./toolkits/hostStatus/handlers.ts";

const bytes = (value: unknown) => Buffer.byteLength(JSON.stringify(value), "utf8");
const decodeHostStatus = Schema.decodeUnknownSync(GoatHostStatusResult);

const makeOversizedHost = (alias: string | null): HostStatusEntry => ({
  host: alias,
  reachability: "ok",
  serverVersion: "0.1.17",
  compatibility: "compatible",
  pressure: {
    level: "ok",
    since: "2026-12-01T00:00:00.000Z",
    reasons: [],
    loadPerCore: 0.1,
    eventLoopDelayMs: 2,
  },
  metrics: {
    sampledAt: 1_796_124_000_000,
    cpuUtilization: 0.12,
    cpuCount: 16,
    availableMemoryBytes: 64 * 1024 ** 3,
    totalMemoryBytes: 128 * 1024 ** 3,
    loadAvg: { oneMinute: 1.2, fiveMinutes: 1.1, fifteenMinutes: 1.0 },
    disk: null,
    platform: "darwin",
    threads: {
      running: 1,
      waiting: 0,
      queued: 0,
      subagentsRunning: 0,
      activity: "idle",
      blockers: Array.from({ length: 12 }, (_, index) => ({
        threadId: `thread-${alias ?? "local"}-${index}`,
        title: `Long running blocker title ${"x".repeat(120)}`,
        reason: "running" as const,
        since: "2026-12-01T00:00:00.000Z",
      })),
    },
    quotas: [],
    providers: Array.from({ length: 12 }, (_, index) => ({
      instanceId: ProviderInstanceId.make(`provider-${index}`),
      driver: ProviderDriverKind.make("codex"),
      displayName: `Provider ${index} ${"y".repeat(60)}`,
      enabled: true,
      cli: "present" as const,
      version: "1.0.0",
    })),
  },
});

const fleet: GoatHostStatusResult = {
  hosts: [null, ...Array.from({ length: 24 }, (_, index) => `host-${index}`)].map(
    makeOversizedHost,
  ),
};

const placementRanking = {
  candidates: fleet.hosts.map((entry, index) => ({
    host: entry.host,
    eligible: true,
    score: index + 1,
    pressure: "ok" as const,
    reasons: [],
  })),
  suggestion: "Use local host.",
};

const baseScope: McpInvocationScope = {
  environmentId: EnvironmentId.make("env-host-status-budget"),
  requestNamespace: "host-status-budget",
  thread: {
    threadId: ThreadId.make("thread-host-status-budget"),
    providerSessionId: "session-host-status-budget",
    providerInstanceId: ProviderInstanceId.make("codex"),
    providerDriver: ProviderDriverKind.make("antigravity"),
  },
  client: undefined,
  capabilities: new Set(["orchestration"] as const),
  issuedAt: 1,
};

const client = McpSchema.McpServerClient.of({
  clientId: 1,
  clientCapabilities: {},
  clientInfo: { name: "host-status-budget", version: "1" },
  protocolVersion: "2025-06-18",
  initializePayload: {
    protocolVersion: "2025-06-18",
    capabilities: {},
    clientInfo: { name: "host-status-budget", version: "1" },
  },
  getClient: Effect.die("unused"),
});

describe("compactHostStatusForBudget", () => {
  it("omits per-host metrics with explicit omittedMetrics on oversized multi-host fan-outs while preserving full placement", () => {
    const oversized: GoatHostStatusResult = {
      ...fleet,
      placement: placementRanking,
    };
    expect(bytes(oversized)).toBeGreaterThan(MCP_RESPONSE_MAX_BYTES);

    const antigravity = compactHostStatusForBudget(oversized, MCP_COMPACT_RESPONSE_MAX_BYTES);
    expect(bytes(antigravity)).toBeLessThanOrEqual(MCP_COMPACT_RESPONSE_MAX_BYTES);
    const decodedAntigravity = decodeHostStatus(antigravity);
    expect(decodedAntigravity.placement).toEqual(placementRanking);
    expect(decodedAntigravity.hosts).toHaveLength(fleet.hosts.length);
    for (const host of decodedAntigravity.hosts) {
      expect(host.metrics).toBeUndefined();
      expect(host.omittedMetrics?.some((item) => item.section === "metrics")).toBe(true);
    }

    const singleHost: GoatHostStatusResult = { hosts: [fleet.hosts[0]!] };
    expect(compactHostStatusForBudget(singleHost, MCP_COMPACT_RESPONSE_MAX_BYTES)).toBe(singleHost);
  });

  const servedLayer = McpHttpServer.toolkitRegistration(
    HostStatusToolkit,
    HostStatusHandlersLayer,
  ).pipe(
    Layer.provide(McpToolAccessTestkit.layerPermissionProfilesOff),
    Layer.provide(
      Layer.mergeAll(
        Layer.mock(HostStatusMcpService.HostStatusMcpService)({
          read: () => Effect.succeed(fleet),
          readForClient: () => Effect.succeed(fleet),
        }),
        Layer.mock(PressureNudger.PressureNudger)({
          observe: () => Effect.void,
          rank: () => Effect.succeed(placementRanking),
        }),
        Layer.mock(DisposableAttach.DisposableAttach)({}),
        Layer.mock(HubMembership.HubMembership)({}),
        Layer.mock(HubParity.HubParity)({}),
        Layer.mock(OpenCodexSync.OpenCodexSync)({}),
        Layer.mock(ChildBootstrap.OpenCodexChildBootstrap)({}),
        Layer.mock(ChildReady.OpenCodexChildReady)({}),
        Layer.mock(Processes.ProcessResourceMonitor)({}),
        Layer.mock(Telemetry.ResourceTelemetry)({}),
        Layer.mock(ServerEnvironment.ServerEnvironment)({}),
        ServerConfig.layerTest("/tmp/host-status-budget", "/tmp/host-status-budget").pipe(
          Layer.provide(NodeServices.layer),
        ),
        Layer.mock(ServerSettings.ServerSettingsService)({}),
      ),
    ),
    Layer.provideMerge(McpHttpServer.layerInProcessMcpServer),
    Layer.provideMerge(McpToolAccessTestkit.liveThreadsLayer),
    Layer.provideMerge(NodeServices.layer),
  );

  it.layer(servedLayer)("served goat_host_status", (it) => {
    it.effect(
      "returns an ok, decodable, bounded placement response to an Antigravity agent thread",
      () =>
        Effect.gen(function* () {
          const server = yield* McpServer.McpServer;
          const result = yield* server
            .callTool({
              name: "goat_host_status",
              arguments: { placement: {} },
            })
            .pipe(
              Effect.provideService(McpInvocationContext, baseScope),
              Effect.provideService(McpSchema.McpServerClient, client),
            );
          assert.isFalse(result.isError ?? false, JSON.stringify(result.content));
          const text = result.content[0]?.type === "text" ? result.content[0].text : "";
          assert.isAtMost(Buffer.byteLength(text, "utf8"), MCP_COMPACT_RESPONSE_MAX_BYTES);
          const decoded = decodeHostStatus(result.structuredContent);
          assert.deepEqual(decoded.placement, placementRanking);
          assert.equal(decoded.hosts.length, fleet.hosts.length);
        }),
    );

    it.effect("returns full uncompacted host metrics to non-thread server-to-server callers", () =>
      Effect.gen(function* () {
        const server = yield* McpServer.McpServer;
        const result = yield* server
          .callTool({
            name: "goat_host_status",
            arguments: { local: true },
          })
          .pipe(
            Effect.provideService(McpInvocationContext, { ...baseScope, thread: undefined }),
            Effect.provideService(McpSchema.McpServerClient, client),
          );
        assert.isFalse(result.isError ?? false);
        const decoded = decodeHostStatus(result.structuredContent);
        assert.equal(decoded.hosts[0]?.metrics?.providers?.length, 12);
      }),
    );
  });
});
