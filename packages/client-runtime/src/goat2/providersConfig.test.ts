import { expect, it } from "@effect/vitest";
import { EnvironmentId, type ServerConfigStreamEvent } from "@goat2/contracts";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import {
  applyServerConfigProjection,
  type ServerConfigProjection,
} from "../state/serverConfigProjection.ts";
import { toV1ServerProvider } from "./providersConfig.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

const CHECKED_AT = "2026-12-01T12:00:00.000Z";
const RESETS_5H = "2026-12-01T17:00:00.000Z";
const RESETS_WEEKLY = "2026-12-08T00:00:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

function makeProviderEntry(
  instanceId: string,
  driver: string,
  overrides: Partial<ServerProviderEntry> = {},
): ServerProviderEntry {
  return {
    instanceId,
    driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "0.95.0",
      status: "ready",
      auth: { status: "authenticated" },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}

it("maps ServerProviderEntry with Codex usageLimits, cli fields, and sanitizes whitespace-only optional strings", () => {
  const codex = toV1ServerProvider(
    makeProviderEntry("codex", "codex", {
      displayName: "   ",
      setup: {
        canAuthenticate: true,
        canInstall: true,
        documentationUrl: "   ",
      },
      probe: {
        installed: true,
        version: "   ",
        installedVersion: "  \t ",
        cli: "present",
        status: "ready",
        auth: {
          status: "authenticated",
          type: "   ",
          label: "  Pro  ",
          email: "  ",
          profileId: " ",
          workspaceId: "",
          endpoint: "  ",
        },
        models: [
          {
            slug: "gpt-5.4",
            name: "GPT-5.4",
            shortName: "   ",
            subProvider: "  ",
            aliases: ["  ", "gpt5"],
            isCustom: false,
            capabilities: {
              optionDescriptors: [
                {
                  type: "select",
                  id: "effort",
                  label: "Effort",
                  description: "  ",
                  currentValue: " ",
                  options: [{ id: "high", label: "High", description: "  " }],
                },
              ],
            },
          },
        ],
        checkedAt: CHECKED_AT,
        message: "   ",
      },
      usage: {
        providerInstanceId: "codex",
        checkedAt: CHECKED_AT,
        windows: [
          {
            id: "session",
            kind: "session",
            label: "5-hour",
            usedPercent: 42,
            resetsAt: RESETS_5H,
            windowDurationMins: 300,
            exhausted: false,
          },
          {
            id: "weekly",
            kind: "weekly",
            label: "Weekly",
            usedPercent: 100,
            resetsAt: RESETS_WEEKLY,
            exhausted: true,
          },
        ],
      },
    }),
  );

  expect(codex.executionLocation).toBe("local");
  expect(codex.slashCommands).toEqual([]);
  expect(codex.skills).toEqual([]);
  expect(codex.displayName).toBeUndefined();
  expect(codex.version).toBeNull();
  expect(codex.installedVersion).toBeNull();
  expect(codex.message).toBeUndefined();
  expect(codex.setup).toEqual({ canAuthenticate: true, canInstall: true });
  expect(codex.cli).toBe("present");
  expect(codex.cliCheckedAt).toBe(CHECKED_AT);
  expect(codex.auth).toEqual({ status: "authenticated", label: "Pro" });
  expect(codex.models).toHaveLength(1);
  expect(codex.models[0]).toMatchObject({
    slug: "gpt-5.4",
    name: "GPT-5.4",
    aliases: ["gpt5"],
  });
  expect(codex.models[0]?.shortName).toBeUndefined();
  expect(codex.models[0]?.subProvider).toBeUndefined();
  expect(codex.usageLimits).toEqual({
    checkedAt: CHECKED_AT,
    windows: [
      {
        id: "session",
        kind: "session",
        label: "5-hour",
        usedPercent: 42,
        resetsAt: RESETS_5H,
        windowDurationMins: 300,
        exhausted: false,
      },
      {
        id: "weekly",
        kind: "weekly",
        label: "Weekly",
        usedPercent: 100,
        resetsAt: RESETS_WEEKLY,
        exhausted: true,
      },
    ],
  });

  const unavailable = toV1ServerProvider(
    makeProviderEntry("claudeAgent", "claudeAgent", {
      usage: {
        providerInstanceId: "claudeAgent",
        checkedAt: CHECKED_AT,
        windows: [],
        status: "unavailable",
      },
    }),
  );
  expect(unavailable.usageLimits).toEqual({
    checkedAt: CHECKED_AT,
    windows: [],
    unavailable: { reason: "probeFailed" },
  });

  const mismatched = toV1ServerProvider(
    makeProviderEntry("codex", "codex", {
      usage: {
        providerInstanceId: "codex-other",
        checkedAt: CHECKED_AT,
        windows: [
          {
            id: "session",
            kind: "session",
            label: "5-hour",
            usedPercent: 80,
          },
        ],
      },
    }),
  );
  expect(mismatched.usageLimits).toBeUndefined();
});

it("emits snapshot then live providerStatuses updates through subscribeServerConfig and feeds applyServerConfigProjection", async () => {
  let providerSubId = "";
  const firstEntry = makeProviderEntry("codex", "codex", {
    usage: {
      providerInstanceId: "codex",
      checkedAt: CHECKED_AT,
      windows: [
        {
          id: "session",
          kind: "session",
          label: "5-hour",
          usedPercent: 25,
          resetsAt: RESETS_5H,
        },
      ],
    },
  });
  const updatedEntry = makeProviderEntry("codex", "codex", {
    usage: {
      providerInstanceId: "codex",
      checkedAt: "2026-12-01T12:05:00.000Z",
      windows: [
        {
          id: "session",
          kind: "session",
          label: "5-hour",
          usedPercent: 60,
          resetsAt: RESETS_5H,
        },
      ],
    },
  });

  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providerSubId = frame.subId;
        push({ type: "providers", subId: frame.subId, providers: [firstEntry] });
      }
    },
  });

  const events = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        yield* session.ready;
        const collected: ServerConfigStreamEvent[] = [];
        const sawInitial = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          session.subscribeServerConfig().pipe(
            Stream.take(3),
            Stream.runForEach((event) =>
              Effect.sync(() => {
                collected.push(event);
              }).pipe(
                Effect.andThen(
                  Effect.suspend(() =>
                    collected.length === 2 ? Deferred.succeed(sawInitial, undefined) : Effect.void,
                  ),
                ),
              ),
            ),
          ),
        );

        yield* Deferred.await(sawInitial);
        expect(collected.map((e) => e.type)).toEqual(["snapshot", "providerStatuses"]);
        host.push({ type: "providers", subId: providerSubId, providers: [updatedEntry] });
        yield* Fiber.join(fiber);
        return collected;
      }),
    ),
  );

  expect(events.map((e) => e.type)).toEqual(["snapshot", "providerStatuses", "providerStatuses"]);

  let projection: Option.Option<ServerConfigProjection> = Option.none();
  for (const event of events) {
    projection = applyServerConfigProjection(projection, event);
  }
  expect(Option.isSome(projection)).toBe(true);
  if (Option.isSome(projection)) {
    expect(projection.value.config.providers).toHaveLength(1);
    expect(projection.value.config.providers[0]?.usageLimits?.windows[0]?.usedPercent).toBe(60);
  }
  expect(
    host.sent.some((frame) => frame.type === "unsubscribe" && frame.subId === providerSubId),
  ).toBe(true);
});

it("handles refused subscribe_providers by emitting empty providerStatuses and keeping config stream alive until close", async () => {
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        push({
          type: "error",
          subId: frame.subId,
          code: "unsupported",
          message: "providers subscription not supported",
        });
      }
    },
  });

  const outcome = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        yield* session.ready;
        const seen: ServerConfigStreamEvent[] = [];
        const sawRefusalFallback = yield* Deferred.make<void>();
        let settled = false;
        const fiber = yield* Effect.forkChild(
          session.subscribeServerConfig().pipe(
            Stream.tap((event) =>
              Effect.sync(() => {
                seen.push(event);
              }).pipe(
                Effect.andThen(
                  Effect.suspend(() =>
                    seen.length === 2
                      ? Deferred.succeed(sawRefusalFallback, undefined)
                      : Effect.void,
                  ),
                ),
              ),
            ),
            Stream.runDrain,
            Effect.flip,
            Effect.tap(() =>
              Effect.sync(() => {
                settled = true;
              }),
            ),
          ),
        );

        yield* Deferred.await(sawRefusalFallback);
        expect(seen.map((event) => event.type)).toEqual(["snapshot", "providerStatuses"]);
        expect(seen[1]?.type === "providerStatuses" ? seen[1].payload.providers : null).toEqual([]);
        // Stream must stay alive even after subscribe_providers was refused.
        yield* Effect.yieldNow;
        expect(settled).toBe(false);

        host.drop(1006, "socket closed by host");
        const error = yield* Fiber.join(fiber);
        return { seen, error };
      }),
    ),
  );

  expect(outcome.seen).toHaveLength(2);
  expect(outcome.error._tag).toBe("RpcClientError");
  expect(outcome.error.message).toContain("socket closed by host");
});

it("skips a single malformed entry in a providers frame without crashing or dropping valid siblings", async () => {
  const validEntry = makeProviderEntry("codex", "codex");
  const malformedEntry = makeProviderEntry("123-invalid-slug!!", "codex");

  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        push({
          type: "providers",
          subId: frame.subId,
          providers: [malformedEntry, validEntry],
        });
      }
    },
  });

  const events = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        return Array.from(
          yield* Stream.runCollect(session.subscribeServerConfig().pipe(Stream.take(2))),
        );
      }),
    ),
  );

  expect(events.map((e) => e.type)).toEqual(["snapshot", "providerStatuses"]);
  const providerEvent = events[1];
  expect(providerEvent?.type).toBe("providerStatuses");
  if (providerEvent?.type === "providerStatuses") {
    expect(providerEvent.payload.providers.map((provider) => provider.instanceId)).toEqual([
      "codex",
    ]);
  }
});

it("preserves provider slashCommands, skills, workspaceSnapshots, showInteractionModeToggle, and catalogDigest", () => {
  const entry: ServerProviderEntry = {
    ...makeProviderEntry("codex", "codex"),
    showInteractionModeToggle: true,
    planMode: { supported: true },
    catalogDigest: "digest-abc-123",
    probe: {
      ...makeProviderEntry("codex", "codex").probe,
      slashCommands: [
        { name: "compact", description: "Compact conversation", input: { hint: "notes" } },
      ],
      skills: [
        {
          name: "review-pr",
          displayName: "Review PR",
          description: "Reviews pull requests",
          path: "/skills/review-pr/SKILL.md",
          scope: "user",
          enabled: true,
        },
      ],
    },
    workspaceSnapshots: [
      {
        cwd: "/repo/app",
        checkedAt: "2026-12-03T00:00:00Z",
        slashCommands: [{ name: "test-all", description: "Run tests" }],
        skills: [
          {
            name: "repo-deploy",
            path: "/repo/app/.goat/skills/repo-deploy/SKILL.md",
            scope: "repo",
            enabled: true,
          },
        ],
      },
    ],
  };

  const provider = toV1ServerProvider(entry);
  expect(provider.showInteractionModeToggle).toBe(true);
  expect(provider.catalogDigest).toBe("digest-abc-123");
  expect(provider.slashCommands).toEqual([
    { name: "compact", description: "Compact conversation", input: { hint: "notes" } },
  ]);
  expect(provider.skills).toEqual([
    expect.objectContaining({
      name: "review-pr",
      displayName: "Review PR",
      path: "/skills/review-pr/SKILL.md",
      scope: "user",
      enabled: true,
    }),
  ]);
  expect(provider.workspaceSnapshots).toEqual([
    expect.objectContaining({
      cwd: "/repo/app",
      slashCommands: [{ name: "test-all", description: "Run tests" }],
      skills: [expect.objectContaining({ name: "repo-deploy", scope: "repo" })],
    }),
  ]);
});

it("keeps each later providers frame's skills on the phone projection, for every provider", async () => {
  // The host sends full lists in every frame; its catalogDigest is no on-demand marker.
  const skill = (name: string, scope: string) => ({
    name,
    path: `/home/me/.${scope}/skills/${name}`,
    scope,
    enabled: true,
  });
  const probing = (instanceId: string, driver: string) =>
    makeProviderEntry(instanceId, driver, { catalogDigest: `${instanceId}-empty` });
  const listed = (instanceId: string, driver: string, own: string, scope: string) => {
    const entry = makeProviderEntry(instanceId, driver, { catalogDigest: `${instanceId}-listed` });
    return {
      ...entry,
      probe: {
        ...entry.probe,
        skills: [skill("goat:team-notes", "goat"), skill(own, scope), skill("common", "agents")],
      },
    };
  };
  let providerSubId = "";
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providerSubId = frame.subId;
        push({
          type: "providers",
          subId: frame.subId,
          providers: [probing("codex", "codex"), probing("claudeAgent", "claudeAgent")],
        });
      }
    },
  });

  const events = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        yield* session.ready;
        const collected: ServerConfigStreamEvent[] = [];
        const sawInitial = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          session.subscribeServerConfig().pipe(
            Stream.take(3),
            Stream.runForEach((event) =>
              Effect.sync(() => {
                collected.push(event);
              }).pipe(
                Effect.andThen(
                  Effect.suspend(() =>
                    collected.length === 2 ? Deferred.succeed(sawInitial, undefined) : Effect.void,
                  ),
                ),
              ),
            ),
          ),
        );
        yield* Deferred.await(sawInitial);
        host.push({
          type: "providers",
          subId: providerSubId,
          providers: [
            listed("codex", "codex", "cxc-loop", "codex"),
            listed("claudeAgent", "claudeAgent", "claude-only", "claude"),
          ],
        });
        yield* Fiber.join(fiber);
        return collected;
      }),
    ),
  );

  let projection: Option.Option<ServerConfigProjection> = Option.none();
  for (const event of events) {
    projection = applyServerConfigProjection(projection, event);
  }
  const providers = Option.getOrThrow(projection).config.providers;
  const skillNames = (instanceId: string) =>
    providers.find((provider) => provider.instanceId === instanceId)?.skills.map((s) => s.name);
  expect(skillNames("codex")).toEqual(["goat:team-notes", "cxc-loop", "common"]);
  expect(skillNames("claudeAgent")).toEqual(["goat:team-notes", "claude-only", "common"]);
});

it("drops blank version with warning and isolates throwing providers state listeners on the phone stream", async () => {
  const { onGoat2ProvidersStateChange, subscribeGoat2ProviderUpdates } = await import("./providersConfig.ts");
  const { makeGoat2Wire } = await import("./wire.ts");
  const origWarn = console.warn;
  const warnCalls: unknown[][] = [];
  console.warn = (...args: unknown[]) => {
    warnCalls.push(args);
  };
  try {
    const piBlank = makeProviderEntry("pi", "pi", {
      probe: {
        ...makeProviderEntry("pi", "pi").probe,
        version: "",
      },
    });
    const codex = makeProviderEntry("codex", "codex");
    let subId = "";
    const host = makeHostDouble({
      onSend(frame, { push }) {
        if (frame.type === "subscribe_providers") {
          subId = frame.subId;
          push({ type: "providers", subId: frame.subId, providers: [piBlank, codex] });
        }
      },
    });

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          let goodListenerCalls = 0;
          const offBad = onGoat2ProvidersStateChange(wire, () => {
            throw new Error("boom in phone listener");
          });
          const offGood = onGoat2ProvidersStateChange(wire, () => {
            goodListenerCalls += 1;
          });
          const collected = Array.from(
            yield* Stream.runCollect(subscribeGoat2ProviderUpdates(wire).pipe(Stream.take(1))),
          );
          offBad();
          offGood();
          return { collected, goodListenerCalls };
        }),
      ),
    );

    expect(subId).not.toBe("");
    expect(result.goodListenerCalls).toBe(1);
    const providers = result.collected[0]!.event.payload.providers;
    expect(providers.map((p) => p.instanceId)).toEqual(["pi", "codex"]);
    expect(providers[0]!.version).toBeNull();
    const piWarns = warnCalls.filter((args) => {
      const text = args.map(String).join(" ");
      return text.includes("pi") && text.includes("version");
    });
    expect(piWarns).toHaveLength(1);
  } finally {
    console.warn = origWarn;
  }
});

it("warns once on dropped nested optional fields and emits one warning without raw invalid input when skipping a bad entry", async () => {
  const { subscribeGoat2ProviderUpdates } = await import("./providersConfig.ts");
  const { makeGoat2Wire } = await import("./wire.ts");
  const origWarn = console.warn;
  const warnCalls: unknown[][] = [];
  console.warn = (...args: unknown[]) => {
    warnCalls.push(args);
  };
  try {
    const nestedBlank = makeProviderEntry("codex", "codex", {
      probe: {
        ...makeProviderEntry("codex", "codex").probe,
        auth: { status: "authenticated", email: "   " },
        models: [
          {
            slug: "gpt-5.4",
            name: "GPT-5.4",
            shortName: "   ",
            isCustom: false,
            capabilities: {
              optionDescriptors: [
                {
                  type: "select",
                  id: "effort",
                  label: "Effort",
                  description: "  ",
                  options: [{ id: "high", label: "High" }],
                },
              ],
            },
          },
        ],
      },
    });
    const secretMalformed = makeProviderEntry("pi-bad", "pi", {
      probe: {
        ...makeProviderEntry("pi-bad", "pi").probe,
        status: "sk-secret-bad-status" as unknown as ServerProviderEntry["probe"]["status"],
      },
    });

    const host = makeHostDouble({
      onSend(frame, { push }) {
        if (frame.type === "subscribe_providers") {
          push({ type: "providers", subId: frame.subId, providers: [nestedBlank, secretMalformed] });
        }
      },
    });

    const collected = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          return Array.from(
            yield* Stream.runCollect(subscribeGoat2ProviderUpdates(wire).pipe(Stream.take(1))),
          );
        }),
      ),
    );

    const providers = collected[0]!.event.payload.providers;
    expect(providers.map((p) => p.instanceId)).toEqual(["codex"]);
    expect(providers[0]!.auth.email).toBeUndefined();
    expect(providers[0]!.models[0]?.shortName).toBeUndefined();

    const nestedWarns = warnCalls.filter((args) => {
      const text = args.map(String).join(" ");
      return (
        text.includes("codex") &&
        text.includes("auth.email") &&
        text.includes("models.shortName") &&
        text.includes("models.capabilities.optionDescriptors.description")
      );
    });
    expect(nestedWarns).toHaveLength(1);

    const skipWarns = warnCalls.filter((args) => args.map(String).join(" ").includes("pi-bad"));
    expect(skipWarns).toHaveLength(1);
    const skipText = skipWarns[0]!.map(String).join(" ");
    expect(skipText).toContain("status");
    expect(skipText).not.toContain("sk-secret-bad-status");
  } finally {
    console.warn = origWarn;
  }
});


it("projects only the host Plan capability to the phone control", () => {
  const entry = makeProviderEntry("codex", "codex", { showInteractionModeToggle: false, planMode: { supported: true } });
  expect(toV1ServerProvider(entry).showInteractionModeToggle).toBe(true);
  expect(toV1ServerProvider({ ...entry, showInteractionModeToggle: true, planMode: { supported: false } }).showInteractionModeToggle).toBe(false);
  const { planMode: _omitted, ...older } = entry;
  expect(toV1ServerProvider({ ...older, showInteractionModeToggle: true }).showInteractionModeToggle).toBe(false);
});

// Drift fixed by the shared @goat2/client sanitizer: the phone used to keep any non-blank sign-in or documentation
// link from the host (javascript:, file:, credentials), while the web kept only safe http(s) links. The phone opens
// both (provider sign-in, Settings > Provider accounts), so it now drops them like the web.
it("drops unsafe provider sign-in and documentation links on the phone like the web", () => {
  const origWarn = console.warn;
  const warnCalls: unknown[][] = [];
  console.warn = (...args: unknown[]) => {
    warnCalls.push(args);
  };
  try {
    const unsafe = toV1ServerProvider(
      makeProviderEntry("acp", "acp", {
        setup: { canAuthenticate: true, canInstall: false, documentationUrl: "file:///etc/passwd" },
        probe: {
          ...makeProviderEntry("acp", "acp").probe,
          auth: {
            status: "unauthenticated",
            action: { elicitationId: "e1", url: "javascript:alert(1)", message: "Sign in" },
          },
        },
      }),
    );
    expect(unsafe.auth.action).toBeUndefined();
    expect(unsafe.setup).toEqual({ canAuthenticate: true, canInstall: false });
    const warned = warnCalls.map((args) => args.map(String).join(" "));
    expect(warned.filter((text) => text.includes("auth.action") && text.includes("setup.documentationUrl"))).toHaveLength(1);
    expect(warned.join(" ")).not.toContain("javascript:");

    const safe = toV1ServerProvider(
      makeProviderEntry("acp", "acp", {
        setup: { canAuthenticate: true, canInstall: false, documentationUrl: "https://example.com/docs" },
        probe: {
          ...makeProviderEntry("acp", "acp").probe,
          auth: {
            status: "unauthenticated",
            action: { elicitationId: "e1", url: "https://example.com/sign-in", message: "Sign in" },
          },
        },
      }),
    );
    expect(safe.auth.action?.url).toBe("https://example.com/sign-in");
    expect(safe.setup?.documentationUrl).toBe("https://example.com/docs");
  } finally {
    console.warn = origWarn;
  }
});

it("retains the boolean persistenceMode descriptor and its explicit false default in the phone inventory", () => {
  const entry = makeProviderEntry("local", "local");
  const descriptor = { type: "boolean", id: "persistenceMode", label: "Persistence", currentValue: false } as const;
  const provider = toV1ServerProvider({
    ...entry,
    probe: {
      ...entry.probe,
      models: [{ slug: "model", name: "Model", isCustom: false, capabilities: { optionDescriptors: [descriptor] } }],
    },
  });
  expect(provider.models[0]?.capabilities?.optionDescriptors).toEqual([descriptor]);
});

it("preserves model videoInput capabilities through v1 ServerProvider decoding", () => {
  const videoInput = {
    maxBytes: 20 * 1024 * 1024,
    maxTotalBytes: 30 * 1024 * 1024,
    mimeTypes: ["video/mp4", "video/quicktime", "video/webm", "video/x-msvideo"],
  };
  const decoded = toV1ServerProvider(
    makeProviderEntry("antigravity", "acp", {
      probe: {
        ...makeProviderEntry("antigravity", "acp").probe,
        models: [
          {
            slug: "gemini-4-neon",
            name: "Gemini 4 Neon",
            isCustom: false,
            aliases: ["antigravity-default"],
            capabilities: {
              optionDescriptors: [],
              videoInput,
            },
          },
        ],
      },
    }),
  );
  expect(decoded.models[0]?.capabilities?.videoInput).toEqual(videoInput);
});

it("preserves model audioInput capabilities through v1 ServerProvider decoding", () => {
  const audioInput = {
    maxBytes: 50 * 1024 * 1024,
    maxTotalBytes: 50 * 1024 * 1024,
    mimeTypes: ["audio/wav", "audio/mpeg", "audio/mp4", "audio/webm", "audio/ogg"],
  };
  const decoded = toV1ServerProvider(
    makeProviderEntry("codex", "codex", {
      probe: {
        ...makeProviderEntry("codex", "codex").probe,
        models: [
          {
            slug: "gpt-6.3-astra",
            name: "GPT-6.3-Astra",
            isCustom: false,
            capabilities: {
              optionDescriptors: [],
              audioInput,
            },
          },
        ],
      },
    }),
  );
  expect(decoded.models[0]?.capabilities?.audioInput).toEqual(audioInput);
});

it("emits an empty providerStatuses sentinel if subscribe_providers ends without emitting any frame", async () => {
  const { subscribeGoat2ProviderUpdates } = await import("./providersConfig.ts");
  const emptyWire = {
    subscribe: () => Stream.empty,
  } as unknown as Parameters<typeof subscribeGoat2ProviderUpdates>[0];
  const collected = await Effect.runPromise(
    Stream.runCollect(subscribeGoat2ProviderUpdates(emptyWire)),
  );
  expect(Array.from(collected)).toEqual([
    {
      providerHandoff: false,
      event: {
        version: 1,
        type: "providerStatuses",
        payload: { providers: [] },
      },
    },
  ]);

  const errorWire = {
    subscribe: () => Stream.fail(new Error("transport closed before providers")),
  } as unknown as Parameters<typeof subscribeGoat2ProviderUpdates>[0];
  const fromError = await Effect.runPromise(
    Stream.runCollect(subscribeGoat2ProviderUpdates(errorWire)),
  );
  expect(Array.from(fromError)).toEqual([
    {
      providerHandoff: false,
      event: {
        version: 1,
        type: "providerStatuses",
        payload: { providers: [] },
      },
    },
  ]);
});

it("emits nothing for providers frames that only move check stamps, and keeps unchanged providers on a real change", async () => {
  const at = (minute: number) => "2026-12-01T12:0" + minute + ":00.000Z";
  const entry = (instanceId: string, checkedAt: string, version = "0.95.0") => {
    const base = makeProviderEntry(instanceId, instanceId);
    return { ...base, probe: { ...base.probe, checkedAt, version } };
  };
  let providerSubId = "";
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providerSubId = frame.subId;
        push({ type: "providers", subId: frame.subId, providers: [entry("codex", at(0)), entry("claudeAgent", at(0))] });
      }
    },
  });

  const events = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false });
        yield* session.ready;
        const collected: ServerConfigStreamEvent[] = [];
        const sawInitial = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          session.subscribeServerConfig().pipe(
            Stream.take(3),
            Stream.runForEach((event) =>
              Effect.sync(() => {
                collected.push(event);
              }).pipe(
                Effect.andThen(
                  Effect.suspend(() => (collected.length === 2 ? Deferred.succeed(sawInitial, undefined) : Effect.void)),
                ),
              ),
            ),
          ),
        );
        yield* Deferred.await(sawInitial);
        for (let minute = 1; minute <= 3; minute += 1) {
          host.push({ type: "providers", subId: providerSubId, providers: [entry("codex", at(minute)), entry("claudeAgent", at(minute))] });
        }
        host.push({
          type: "providers",
          subId: providerSubId,
          providers: [entry("codex", at(4)), entry("claudeAgent", at(4), "0.96.0")],
        });
        yield* Fiber.join(fiber);
        return collected;
      }),
    ),
  );

  expect(events.map((event) => event.type)).toEqual(["snapshot", "providerStatuses", "providerStatuses"]);
  const [, first, second] = events;
  if (first?.type !== "providerStatuses" || second?.type !== "providerStatuses") throw new Error("unreachable");
  // Before: the third event was the first re-check, which changed nothing but its stamps.
  expect(second.payload.providers.map((provider) => provider.version)).toEqual(["0.95.0", "0.96.0"]);
  expect(second.payload.providers[0]).toBe(first.payload.providers[0]);
  expect(second.payload.providers[1]!.checkedAt).toBe(at(4));
});

it("emits the corrected list after a row whose check stamp was missing", async () => {
  const good = makeProviderEntry("codex", "codex");
  const { checkedAt: _dropped, ...probeWithoutStamp } = good.probe;
  const broken = { ...good, probe: probeWithoutStamp } as unknown as ServerProviderEntry;
  let providerSubId = "";
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providerSubId = frame.subId;
        push({ type: "providers", subId: frame.subId, providers: [broken] });
      }
    },
  });
  const events = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false });
        yield* session.ready;
        const collected: ServerConfigStreamEvent[] = [];
        const sawInitial = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          session.subscribeServerConfig().pipe(
            Stream.take(3),
            Stream.runForEach((event) =>
              Effect.sync(() => {
                collected.push(event);
              }).pipe(
                Effect.andThen(
                  Effect.suspend(() => (collected.length === 2 ? Deferred.succeed(sawInitial, undefined) : Effect.void)),
                ),
              ),
            ),
          ),
        );
        yield* Deferred.await(sawInitial);
        host.push({ type: "providers", subId: providerSubId, providers: [good] });
        yield* Fiber.join(fiber);
        return collected;
      }),
    ),
  );
  const [, first, second] = events;
  if (first?.type !== "providerStatuses" || second?.type !== "providerStatuses") throw new Error("unreachable");
  expect(first.payload.providers).toEqual([]);
  // Before: the corrected row compared equal to the malformed one apart from its stamp and was dropped.
  expect(second.payload.providers.map((provider) => provider.instanceId)).toEqual(["codex"]);
});

it("applies every frame of a burst in order: a change and its revert both land", async () => {
  const entry = (enabled: boolean) => ({ ...makeProviderEntry("codex", "codex"), enabled });
  let providerSubId = "";
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providerSubId = frame.subId;
        push({ type: "providers", subId: frame.subId, providers: [entry(true)] });
      }
    },
  });
  const events = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false });
        yield* session.ready;
        const collected: ServerConfigStreamEvent[] = [];
        const sawInitial = yield* Deferred.make<void>();
        const release = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          session.subscribeServerConfig().pipe(
            Stream.take(4),
            Stream.runForEach((event) =>
              Effect.sync(() => {
                collected.push(event);
              }).pipe(
                Effect.andThen(
                  Effect.suspend(() =>
                    collected.length === 2
                      ? Deferred.succeed(sawInitial, undefined).pipe(Effect.andThen(Deferred.await(release)))
                      : Effect.void,
                  ),
                ),
              ),
            ),
          ),
        );
        yield* Deferred.await(sawInitial);
        // While the reader is busy, the host disables the provider and enables it again: one burst.
        host.push({ type: "providers", subId: providerSubId, providers: [entry(false)] });
        host.push({ type: "providers", subId: providerSubId, providers: [entry(true)] });
        yield* Deferred.succeed(release, undefined);
        yield* Fiber.join(fiber);
        return collected;
      }),
    ),
  );
  const enabled = events.flatMap((event) =>
    event.type === "providerStatuses" ? [event.payload.providers.map((provider) => provider.enabled)] : [],
  );
  // Before: the revert was compared with the list before the burst and dropped, leaving the provider disabled.
  expect(enabled).toEqual([[true], [false], [true]]);
});
