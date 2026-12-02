// @effect-diagnostics nodeBuiltinImport:off -- a scratch fake pen executable stands in for the real one.
import * as NodeCrypto from "node:crypto";
import * as NodeFSP from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Scope from "effect/Scope";
import * as TestClock from "effect/testing/TestClock";

import { type PenRegistrationEvent, register } from "./PenRegistrar.ts";

const scratch = (script: string) =>
  Effect.acquireRelease(
    Effect.promise(async () => {
      const dir = await NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat-pen-register-"));
      const executablePath = NodePath.join(dir, "pen");
      await NodeFSP.writeFile(executablePath, `#!/bin/sh\n${script}\n`, { mode: 0o755 });
      return { dir, executablePath };
    }),
    ({ dir }) => Effect.promise(() => NodeFSP.rm(dir, { recursive: true, force: true })),
  );

const HOLDS = [
  'printf "%s\\n" "$*" > "$PEN_HOME/argv"',
  'env > "$PEN_HOME/env"',
  'IFS= read -r key; printf "%s" "$key" > "$PEN_HOME/key"',
  "echo 'pen-service v1 registered goat abcdefghijklmnopqrstuvwxyz'",
  "cat > /dev/null",
].join("\n");

it.live("registers as goat with K on stdin only and lets go when its scope closes", () =>
  Effect.gen(function* () {
    const { dir, executablePath } = yield* scratch(HOLDS);
    const key = NodeCrypto.randomBytes(32);
    const scope = yield* Scope.make();
    const registration = yield* register({ executablePath, stateDir: dir, port: 4321, key }).pipe(
      Scope.provide(scope),
    );
    expect(registration.id).toBe("abcdefghijklmnopqrstuvwxyz");
    const read = (name: string) =>
      Effect.promise(() => NodeFSP.readFile(NodePath.join(dir, name), "utf8"));
    expect(yield* read("argv")).toBe("service register goat --port 4321\n");
    expect(yield* read("key")).toBe(key.toString("base64url"));
    const env = yield* read("env");
    expect(env).toContain(`PEN_HOME=${dir}`);
    expect(env).not.toContain(key.toString("base64url"));
    expect(env).not.toMatch(/^GOAT_/mu);
    expect(yield* Deferred.isDone(registration.lost)).toBe(false);
    yield* Scope.close(scope, Exit.void);
    yield* Deferred.await(registration.lost);
  }).pipe(Effect.scoped),
);

it.live(
  "reports a refusal or a wrong answer, and marks the registration lost when its child exits",
  () =>
    Effect.gen(function* () {
      const refused = yield* scratch("echo 'pen service: no pen daemon is running' >&2\nexit 2");
      const error = yield* register({
        executablePath: refused.executablePath,
        stateDir: refused.dir,
        port: 4321,
        key: NodeCrypto.randomBytes(32),
      }).pipe(Effect.flip);
      expect(error.reason).toBe("pen service: no pen daemon is running");
      const exiting = yield* scratch(
        [
          "IFS= read -r key",
          "echo 'pen-service v1 registered goat abc'",
          "IFS= read -r wait_for_release",
          "exit 3",
        ].join("\n"),
      );
      const wrong = yield* scratch(
        "IFS= read -r key\necho 'pen-service v1 registered other abc'\ncat > /dev/null",
      );
      expect(
        (yield* register({
          executablePath: wrong.executablePath,
          stateDir: wrong.dir,
          port: 4321,
          key: NodeCrypto.randomBytes(32),
        }).pipe(Effect.flip)).reason,
      ).toBe("pen answered something other than its registered line");
      const scope = yield* Scope.make();
      const registration = yield* register({
        executablePath: exiting.executablePath,
        stateDir: exiting.dir,
        port: 4321,
        key: NodeCrypto.randomBytes(32),
      }).pipe(Scope.provide(scope));
      yield* Scope.close(scope, Exit.void);
      yield* Deferred.await(registration.lost);
    }).pipe(Effect.scoped),
);

it.live(
  "serializes v1.3 control ops, routes invite events without breaking waiters, and surfaces refusals",
  () =>
    Effect.gen(function* () {
      const script = [
        "IFS= read -r key",
        "echo 'pen-service v1 registered goat abcdefghijklmnopqrstuvwxyz'",
        "while IFS= read -r line; do",
        '  printf "%s\\n" "$line" >> "$PEN_HOME/ops.log"',
        '  case "$line" in',
        '    *\'"op":"service.clients"\'*)',
        '      case "$line" in',
        '        *\'"gen":99\'*) echo \'{"t":"refused","op":"service.clients","gen":99,"reason":"bad gen"}\' ;;',
        '        *) echo \'{"t":"clients","gen":1}\' ;;',
        "      esac",
        "      ;;",
        '    *\'"op":"service.invite"\'*)',
        '      echo \'{"t":"invite-burned","id":"AAAAAAAAAAAAAAAA"}\'',
        '      echo \'{"t":"invite","id":"AAAAAAAAAAAAAAAA"}\'',
        "      ;;",
        '    *\'"op":"service.invite.cancel"\'*)',
        '      echo \'{"t":"invite-exhausted","id":"AAAAAAAAAAAAAAAA"}\'',
        '      echo \'{"t":"invite-cancelled","id":"AAAAAAAAAAAAAAAA","was":"live"}\'',
        "      ;;",
        "  esac",
        "done",
      ].join("\n");
      const { dir, executablePath } = yield* scratch(script);
      const events: Array<PenRegistrationEvent> = [];
      const registration = yield* register({
        executablePath,
        stateDir: dir,
        port: 4321,
        key: NodeCrypto.randomBytes(32),
        onEvent: (event) => {
          events.push(event);
        },
      });
      const clientKey = NodeCrypto.randomBytes(32).toString("base64url");
      const psk = NodeCrypto.randomBytes(32).toString("base64url");
      // Run ops concurrently; Semaphore(1) must serialize them in order.
      yield* Effect.all(
        [
          registration.setClients({
            gen: 1,
            clients: [{ id: "a".repeat(26), noisePub: clientKey }],
          }),
          registration.setInvite({
            id: "AAAAAAAAAAAAAAAA",
            psk,
            expiresAt: 1_900_000_000_000,
          }),
          registration.cancelInvite({ id: "AAAAAAAAAAAAAAAA" }),
        ],
        { concurrency: "unbounded" },
      );
      expect(events).toEqual([
        { t: "invite-burned", id: "AAAAAAAAAAAAAAAA" },
        { t: "invite-exhausted", id: "AAAAAAAAAAAAAAAA" },
      ]);
      // Refusals fail with the reason and leave the registration alive.
      const refused = yield* registration.setClients({ gen: 99, clients: [] }).pipe(Effect.flip);
      expect(refused.reason).toBe("bad gen");
      expect(yield* Deferred.isDone(registration.lost)).toBe(false);
      // Registration still accepts ops after a refusal.
      yield* registration.setClients({ gen: 2, clients: [] });
      const log = yield* Effect.promise(() =>
        NodeFSP.readFile(NodePath.join(dir, "ops.log"), "utf8"),
      );
      const lines = log
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line) as { op: string });
      expect(lines.map((entry) => entry.op)).toEqual([
        "service.clients",
        "service.invite",
        "service.invite.cancel",
        "service.clients",
        "service.clients",
      ]);
    }).pipe(Effect.scoped),
);

it.effect(
  "tears down and kills the registration child when a control op times out so late answers cannot misalign ops",
  () =>
    Effect.gen(function* () {
      const script = [
        "IFS= read -r key",
        "echo 'pen-service v1 registered goat abcdefghijklmnopqrstuvwxyz'",
        "cat > /dev/null",
      ].join("\n");
      const { dir, executablePath } = yield* scratch(script);
      const registration = yield* register({
        executablePath,
        stateDir: dir,
        port: 4321,
        key: NodeCrypto.randomBytes(32),
      });
      const opFiber = yield* registration
        .setClients({ gen: 1, clients: [] })
        .pipe(Effect.flip, Effect.forkChild({ startImmediately: true }));
      yield* TestClock.adjust("5 seconds");
      const timedOut = yield* Fiber.join(opFiber);
      expect(timedOut.reason).toBe("pen control op timed out");
      yield* Deferred.await(registration.lost);
      const next = yield* registration.setClients({ gen: 2, clients: [] }).pipe(Effect.flip);
      expect(next.reason).toBe("pen registration is closed");
    }).pipe(Effect.scoped),
);
