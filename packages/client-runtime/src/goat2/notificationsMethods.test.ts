import { it } from "@effect/vitest";
import { Effect, Fiber, Stream } from "effect";
import { describe, expect } from "vite-plus/test";
import { DEFAULT_HOST_SETTINGS } from "@goat2/client";
import { GOAT2_NOTIFICATIONS_METHODS } from "@goat2/client/notifications";
import {
  GOAT2_PHONE_ALERTS_CAPABILITY,
  GOAT2_PHONE_ALERTS_METHOD,
  GOAT2_PHONE_ALERTS_SUPPORTED_METHOD,
  readGoat2NotificationSettings,
  registerGoat2NotificationsMethods,
  sendGoat2ClientPresence,
  updateGoat2NotificationSettings,
} from "./notificationsMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import type { Goat2Wire } from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

describe("goat2 notificationsMethods", () => {
  it.effect("never routes or confirms Last used from unreadable, newer or unknown settings defaults", () =>
    Effect.scoped(Effect.gen(function* () {
      for (const kind of ["unreadable", "newer", "future_issue", "mcp_servers"]) {
        const host = makeHostDouble({
          subscriptions: {
            subscribe_settings: [{
              type: "settings",
              settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: kind === "mcp_servers" ? "desk" : "last" },
              settingsReadIssue: { kind },
            }],
          },
        });
        const wire = yield* makeGoat2Wire(host.socket);
        const read = yield* readGoat2NotificationSettings(wire);
        if (kind === "mcp_servers") {
          expect(read).toMatchObject({ ok: true, defaultExecutionMachine: "desk" });
        } else {
          expect(read).toMatchObject({ ok: true, executionMachineReadFailed: true });
          expect(read).not.toHaveProperty("defaultExecutionMachine");
          expect(yield* updateGoat2NotificationSettings(wire, { defaultExecutionMachine: "last" }))
            .toMatchObject({ ok: false });
        }
      }
    })),
  );

  it.effect("rejects invalid execution choices at the mobile method boundary before sending a patch", () =>
    Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: { subscribe_settings: [{ type: "settings", settings: DEFAULT_HOST_SETTINGS }] },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const update = registerGoat2NotificationsMethods()[GOAT2_NOTIFICATIONS_METHODS.update];
      for (const defaultExecutionMachine of [null, " bad", "desk/other", "a".repeat(257)]) {
        expect(yield* update(wire, { defaultExecutionMachine })).toMatchObject({ ok: false });
      }
      expect(host.sent.some((f) => f.type === "update_settings")).toBe(false);
    })),
  );

  it.effect("saves only the execution machine and verifies it on the next settings frame", () =>
    Effect.scoped(Effect.gen(function* () {
      let saved = "hub";
      const host = makeHostDouble({
        command: (frame) => {
          if (frame.type === "update_settings" && frame.defaultExecutionMachine === "desk") saved = "desk";
          return { type: "command_result", ok: true };
        },
        subscriptions: {
          subscribe_settings: () => [
            { type: "settings", settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: saved } },
          ],
        },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      expect(yield* readGoat2NotificationSettings(wire)).toMatchObject({ defaultExecutionMachine: "hub" });
      expect(yield* updateGoat2NotificationSettings(wire, { defaultExecutionMachine: "desk" }))
        .toMatchObject({ ok: true, defaultExecutionMachine: "desk" });
      const sent = host.sent.find((f) => f.type === "update_settings");
      expect(Object.keys(sent ?? {}).sort()).toEqual(["clientRequestId", "defaultExecutionMachine", "reqId", "type"]);
      expect(yield* updateGoat2NotificationSettings(wire, { defaultExecutionMachine: "last" }))
        .toMatchObject({ ok: false });
      expect(host.sent.filter((f) => f.type === "subscribe_settings")).toHaveLength(3);
    })),
  );

  it.effect("does not infer last or trust an acknowledgement from an older destination", () =>
    Effect.scoped(Effect.gen(function* () {
      const { defaultExecutionMachine: _ignored, ...older } = DEFAULT_HOST_SETTINGS;
      const host = makeHostDouble({
        subscriptions: { subscribe_settings: [{ type: "settings", settings: older }] },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const before = yield* readGoat2NotificationSettings(wire);
      expect(before.ok).toBe(true);
      expect(before).not.toHaveProperty("defaultExecutionMachine");
      const result = yield* updateGoat2NotificationSettings(wire, { defaultExecutionMachine: "last" });
      expect(result).toMatchObject({ ok: false, message: expect.stringMatching(/update/i) });
    })),
  );

  it.effect("reads host notification settings and reflects settings:write scope", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const host = makeHostDouble({
          hello: {
            type: "phone_hello",
            hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
            environmentId: "env-1",
            label: "Machine",
            phoneId: "abcdefghijklmnopqrstuvwxyz",
            scopes: ["orchestration:read", "settings:write"],
          },
          subscriptions: {
            subscribe_settings: [
              {
                type: "settings",
                settings: {
                  goatBotAlerts: "needs_you",
                  notifications: {
                    quietHours: { enabled: true, start: "22:00", end: "07:30", timezone: "UTC" },
                    turnCompleteMode: "long_only",
                    phoneOnlyWhenAway: true,
                    awayAfterSecs: 90,
                    heldEscalationSecs: 15,
                    muteExemptNeedsYou: true,
                  },
                } as never,
              },
            ],
          },
        });
        const wire = yield* makeGoat2Wire(host.socket);
        const res = yield* readGoat2NotificationSettings(wire as unknown as Goat2Wire);
        expect(res).toEqual({
          ok: true,
          canWrite: true,
          goatBotAlerts: "needs_you",
          // Absent on an older host's settings: the host default (on).
          promptSuggestions: true,
          notifications: {
            quietHours: { enabled: true, start: "22:00", end: "07:30", timezone: "UTC" },
            turnCompleteMode: "long_only",
            phoneOnlyWhenAway: true,
            awayAfterSecs: 90,
            heldEscalationSecs: 15,
            muteExemptNeedsYou: true,
          },
        });
        expect(host.sent.some((f) => f.type === "subscribe_settings")).toBe(true);
      }),
    ),
  );

  it.effect("sends narrow update_settings with only notification fields and rejects empty patch", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const host = makeHostDouble({
          hello: {
            type: "phone_hello",
            hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
            environmentId: "env-1",
            label: "Machine",
            phoneId: "abcdefghijklmnopqrstuvwxyz",
            scopes: ["settings:write"],
          },
          command: (frame) =>
            frame.type === "update_settings"
              ? { type: "command_result", ok: true }
              : undefined,
        });
        const wire = yield* makeGoat2Wire(host.socket);
        const empty = yield* updateGoat2NotificationSettings(wire as unknown as Goat2Wire, {});
        expect(empty.ok).toBe(false);
        expect(host.sent.filter((f) => f.type === "update_settings")).toHaveLength(0);

        const updated = yield* updateGoat2NotificationSettings(wire as unknown as Goat2Wire, {
          notifications: {
            turnCompleteMode: "always",
            phoneOnlyWhenAway: false,
            awayAfterSecs: 60,
            heldEscalationSecs: 0,
            muteExemptNeedsYou: true,
          },
        });
        expect(updated.ok).toBe(true);
        const sent = host.sent.find((f) => f.type === "update_settings");
        expect(sent).toMatchObject({
          type: "update_settings",
          notifications: { turnCompleteMode: "always", phoneOnlyWhenAway: false, heldEscalationSecs: 0 },
        });
        expect(Object.keys(sent ?? {}).sort()).toEqual(["clientRequestId", "notifications", "reqId", "type"]);

        // The composer's prompt suggestions switch goes the same narrow way, on its own.
        const switched = yield* updateGoat2NotificationSettings(wire as unknown as Goat2Wire, {
          promptSuggestions: false,
        });
        expect(switched).toMatchObject({ ok: true, promptSuggestions: false });
        const sentSwitch = host.sent.filter((f) => f.type === "update_settings").at(-1);
        expect(Object.keys(sentSwitch ?? {}).sort()).toEqual(["clientRequestId", "promptSuggestions", "reqId", "type"]);
      }),
    ),
  );

  it.effect("sends fire-and-forget set_client_presence with monotonic seq and mobile deviceKind", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const host = makeHostDouble();
        const wire = yield* makeGoat2Wire(host.socket);
        yield* sendGoat2ClientPresence(wire as unknown as Goat2Wire, {
          focused: true,
          visible: true,
          activeThreadIds: ["thr-1"],
          viewingInbox: false,
          bannersDeliverable: true,
        });
        yield* sendGoat2ClientPresence(wire as unknown as Goat2Wire, {
          focused: true,
          visible: true,
          activeThreadIds: [],
          viewingInbox: true,
          bannersDeliverable: true,
        });
        const frames = host.sent.filter((f) => f.type === "set_client_presence");
        expect(frames).toHaveLength(2);
        expect(frames[0]).toMatchObject({
          type: "set_client_presence",
          seq: 1,
          deviceKind: "mobile",
          mode: "threads",
          activeThreadIds: ["thr-1"],
        });
        expect(frames[1]).toMatchObject({
          type: "set_client_presence",
          seq: 2,
          deviceKind: "mobile",
          mode: "inbox",
          activeThreadIds: [],
        });
      }),
    ),
  );

  it.effect("exposes subscribeDismissals stream method wired to wire.notificationDismissals", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const host = makeHostDouble();
        const wire = yield* makeGoat2Wire(host.socket);
        const methods = registerGoat2NotificationsMethods();
        const subscribe = methods[GOAT2_NOTIFICATIONS_METHODS.subscribeDismissals];
        const fiber = yield* Effect.forkChild(
          Stream.runCollect(subscribe(wire as unknown as Goat2Wire).pipe(Stream.take(1))),
        );
        yield* Effect.yieldNow;
        host.push({
          type: "notification_dismissed",
          sequence: 7,
          threadId: "thr-7",
          requestId: "req-7",
          reason: "request_resolved",
          threadOpenAsks: 0,
          badgeCount: 0,
        });
        const items = Array.from(yield* Fiber.join(fiber));
        expect(items).toEqual([
          {
            type: "notification_dismissed",
            sequence: 7,
            threadId: "thr-7",
            requestId: "req-7",
            reason: "request_resolved",
            threadOpenAsks: 0,
            badgeCount: 0,
          },
        ]);
      }),
    ),
  );

  it.effect("names whether the host decides phone alerts (phone_alerts/1) and hands over its alert stream", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const methods = registerGoat2NotificationsMethods();
        for (const capabilities of [[], [GOAT2_PHONE_ALERTS_CAPABILITY]]) {
          const host = makeHostDouble({
            hello: {
              type: "phone_hello",
              hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
              environmentId: "env-1",
              label: "Machine",
              phoneId: "abcdefghijklmnopqrstuvwxyz",
            },
          });
          const wire = (yield* makeGoat2Wire(host.socket)) as Goat2Wire;
          expect(yield* methods[GOAT2_PHONE_ALERTS_SUPPORTED_METHOD](wire)).toBe(capabilities.length > 0);
          expect(methods[GOAT2_PHONE_ALERTS_METHOD](wire)).toBe(wire.phoneAlerts);
        }
      }),
    ),
  );
});
