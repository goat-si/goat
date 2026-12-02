// @effect-diagnostics nodeBuiltinImport:off -- These tests execute bounded POSIX shell submissions.
import * as NodeChildProcess from "node:child_process";
import * as HostProcess from "@goat/shared/HostProcess";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as GoatProjectFileLoader from "./GoatProjectFileLoader.ts";
import { describe, expect, it } from "@effect/vitest";
import {
  ProjectId,
  TerminalNotRunningError,
  type TerminalEvent,
  type TerminalOpenInput,
  type TerminalSessionSnapshot,
} from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import { TestClock } from "effect/testing";

import * as ServerSettings from "../serverSettings.ts";
import * as TerminalManager from "../terminal/Manager.ts";
import * as ProjectService from "./ProjectService.ts";
import * as ProjectSetupScriptRunner from "./ProjectSetupScriptRunner.ts";

const threadId = "thread-1";
const terminalId = "setup-setup";
const event = { threadId, terminalId, sequence: 1, createdAt: "2026-01-01T00:00:00.000Z" };

const openSnapshot = (history: string): TerminalSessionSnapshot => ({
  threadId,
  terminalId,
  cwd: "/repo/.t3/worktrees/feature",
  worktreePath: null,
  status: "running",
  pid: 123,
  history,
  exitCode: null,
  exitSignal: null,
  label: "zsh",
  updatedAt: "2026-01-01T00:00:00.000Z",
});

const makeHarness = Effect.fn(function* (options: {
  readonly command?: string;
  readonly history?: string;
  readonly opening?: Deferred.Deferred<void>;
  readonly shell?: string | null;
  readonly stopOnSettle?: boolean;
  readonly trigger?: "setup" | "settle";
}) {
  const listeners = new Set<(event: TerminalEvent) => Effect.Effect<void>>();
  const closed: Array<string | undefined> = [];
  const writes = yield* Queue.unbounded<string>();
  const opens = yield* Queue.unbounded<TerminalOpenInput>();
  const outputLines = yield* Queue.unbounded<string>();
  const terminals = Layer.mock(TerminalManager.TerminalManager)({
    open: (input) =>
      Queue.offer(opens, input).pipe(
        Effect.andThen(
          options.opening
            ? Deferred.succeed(options.opening, undefined).pipe(Effect.andThen(Effect.never))
            : Effect.void,
        ),
        Effect.as(openSnapshot(options.history ?? "")),
      ),
    getShell: () =>
      options.shell === null
        ? Effect.fail(new TerminalNotRunningError({ threadId, terminalId }))
        : Effect.succeed(options.shell ?? "/bin/zsh"),
    subscribe: (listener) =>
      Effect.sync(() => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      }),
    write: (input) => Queue.offer(writes, input.data).pipe(Effect.asVoid),
    close: (input) =>
      Effect.sync(() => {
        closed.push(input.terminalId);
      }),
    closeIdle: () => Effect.void,
    closeOnSettle: () => Effect.void,
  });
  const runner = yield* ProjectSetupScriptRunner.make.pipe(
    Effect.provide(
      Layer.mergeAll(
        terminals,
        Layer.mock(ProjectService.ProjectService)({}),
        ServerSettings.layerTest(),
        NodeCrypto.layer,
        GoatProjectFileLoader.layer,
      ).pipe(Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))),
    ),
  );
  const start = runner
    .runForThread({
      threadId,
      ...(options.trigger ? { trigger: options.trigger } : {}),
      worktreePath: "/repo/.t3/worktrees/feature",
      observeCompletion: { onOutputLine: (line) => Queue.offer(outputLines, line) },
      project: {
        id: ProjectId.make("project-1"),
        workspaceRoot: "/repo",
        scripts: [
          {
            id: options.trigger === "settle" ? "settle" : "setup",
            name: options.trigger === "settle" ? "Settle" : "Setup",
            command: options.command ?? "vp i",
            icon: "configure",
            runOnWorktreeCreate: options.trigger !== "settle",
            runOnSettle: options.trigger === "settle",
            stopOnSettle: options.stopOnSettle ?? false,
          },
        ],
      },
    })
    .pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)));
  const emit = (terminalEvent: TerminalEvent) =>
    Effect.forEach([...listeners], (listener) => listener(terminalEvent), { discard: true });
  return { start, listeners, writes, opens, closed, outputLines, emit };
});

const setup = Effect.fn(function* (
  options: {
    readonly command?: string;
    readonly history?: string;
    readonly shell?: string | null;
    readonly stopOnSettle?: boolean;
    readonly trigger?: "setup" | "settle";
  } = {},
) {
  const harness = yield* makeHarness(options);
  const result = yield* harness.start;
  const completion = result.status === "started" ? result.completion : undefined;
  if (!completion) return yield* Effect.die("setup did not start an observed run");
  return { ...harness, result, completion };
});

describe("ProjectSetupScriptRunner", () => {
  it.effect("closes a successful settle shell even while its prompt is still busy", () =>
    Effect.gen(function* () {
      const { result, completion, writes, emit, closed } = yield* setup({ trigger: "settle" });
      if (result.status !== "started") return yield* Effect.die("settle did not start");
      const settleEvent = { ...event, terminalId: result.terminalId };
      yield* emit({ ...settleEvent, type: "output", data: "% \x1b[?2004h" });
      const sentinel = (yield* Queue.take(writes)).match(/__GOAT_SETUP_DONE___[a-f0-9]+:/)?.[0];
      // No prompt follows: the prompt hook is still running when the wait for it ends.
      yield* emit({ ...settleEvent, type: "output", data: `\r\n${sentinel}0\r\n` });
      const done = yield* completion.pipe(Effect.forkChild({ startImmediately: true }));
      yield* TestClock.adjust("1 second");
      expect(yield* Fiber.join(done)).toMatchObject({ exitCode: 0 });
      expect(closed).toEqual([result.terminalId]);
    }),
  );

  it.effect("passes the action's settlement opt-in to its terminal", () =>
    Effect.gen(function* () {
      const { opens } = yield* setup({ stopOnSettle: true });
      expect((yield* Queue.take(opens)).stopOnSettle).toBe(true);
    }),
  );
  it.effect("writes immediately when the spawned fallback is PowerShell", () =>
    Effect.gen(function* () {
      const { writes } = yield* setup({
        shell: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
      });
      expect(yield* Queue.take(writes)).toContain("$global:LASTEXITCODE");
    }),
  );

  it.effect("types an escaped Nushell wrapper once its line editor starts", () =>
    Effect.gen(function* () {
      const command =
        'print "quoted"; print \'C:\\tools\'; print "$env.PATH"\nexit 7 # comment\r\n\t';
      const escaped =
        'print \\"quoted\\"; print \'C:\\\\tools\'; print \\"$env.PATH\\"\\u{a}exit 7 # comment\\u{d}\\u{a}\\u{9}';
      const { writes, emit } = yield* setup({ shell: "/opt/homebrew/bin/nu", command });
      yield* TestClock.adjust("1 second");
      expect(yield* Queue.size(writes)).toBe(0);
      yield* emit({ ...event, type: "output", data: "> \x1b[?2004h" });
      const written = yield* Queue.take(writes);
      const sentinel = written.match(/__GOAT_SETUP_DONE___[0-9a-f]{32}:/)?.[0];
      expect(sentinel).toBeDefined();
      expect(written).toBe(
        ` ${[
          "$env.LAST_EXIT_CODE = 0",
          "let __goatf = try { mktemp --tmpdir-path $env.GOAT_WORKTREE_PATH --suffix .nu .goat-setup-XXXXXXXX } catch {|e| print -e $e.msg; null }",
          `if $__goatf == null { $env.LAST_EXIT_CODE = 1 } else { try { [$"rm --permanent ($__goatf | to nuon)" "${escaped}"] | str join (char newline) | save --force --raw $__goatf; ^$nu.current-exe --login --commands $"cd $env.GOAT_WORKTREE_PATH; source ($__goatf | to nuon)" } catch {|e| if $e != null and $e.exit_code? == null { print -e $e.msg }; if $env.LAST_EXIT_CODE == 0 { $env.LAST_EXIT_CODE = 1 } } }`,
          "let __goatc = $env.LAST_EXIT_CODE",
          "try { if $__goatf != null and ($__goatf | path exists) { rm --permanent $__goatf } } catch {|e| print -e $e.msg }",
          `print $"\\n${sentinel}($__goatc)"`,
        ].join("; ")}\r`,
      );
    }),
  );

  it.effect("shows a startup prompt and types only once the line editor starts", () =>
    Effect.gen(function* () {
      const { result, writes, outputLines, emit } = yield* setup();
      expect(result).toMatchObject({ status: "started", terminalId });

      yield* emit({ ...event, type: "output", data: "Missing Node.\r\nInstall it? [y/N]: " });
      yield* emit({ ...event, type: "activity", hasRunningSubprocess: true, label: "fnm" });
      yield* TestClock.adjust("1 minute");
      expect(yield* Queue.size(writes)).toBe(0);
      expect(yield* Queue.takeAll(outputLines)).toEqual(["Missing Node.", "Install it? [y/N]:"]);

      yield* emit({ ...event, type: "activity", hasRunningSubprocess: false, label: "zsh" });
      yield* emit({ ...event, type: "output", data: "\r\n% \x1b[?2004h" });
      expect(yield* Queue.take(writes)).toContain("vp i");
    }),
  );

  // quarantine: #3700 POSIX command execution requires /bin/sh.
  describe.skipIf(HostProcess.Platform.defaultValue() === "win32")("POSIX submissions", () => {
    it.effect("submits exactly the setup command as one POSIX line", () =>
      Effect.gen(function* () {
        const { writes, emit } = yield* setup();
        yield* emit({ ...event, type: "output", data: "\x1b[?2004h" });
        const submitted = yield* Queue.take(writes);
        expect(submitted.endsWith("\r")).toBe(true);
        expect(submitted.slice(0, -1)).not.toMatch(/[\r\n]/);
        const output = NodeChildProcess.execFileSync(
          "/bin/sh",
          ["-c", `vp() { printf 'invoked:%s\\n' "$*"; }; ${submitted.trim()}`],
          { encoding: "utf8" },
        );
        expect(output).toMatch(/^invoked:i\n\n__GOAT_SETUP_DONE___[0-9a-f]{32}:0\n$/);
      }),
    );

    it.effect("encodes long multiline POSIX scripts in bounded terminal lines", () =>
      Effect.gen(function* () {
        const command = Array.from(
          { length: 160 },
          (_, i) => `printf '%s\\n' "line-${i} café"`,
        ).join("\n");
        const { writes, emit } = yield* setup({ command });
        yield* emit({ ...event, type: "output", data: "\x1b[?2004h" });
        const submitted = yield* Queue.take(writes);
        expect(submitted.endsWith("\r")).toBe(true);
        expect(submitted.startsWith(" \x1b[200~")).toBe(true);
        expect(submitted.endsWith("\x1b[201~\r")).toBe(true);
        const shellInput = submitted.replace("\x1b[200~", "").replace("\x1b[201~", "");
        for (const line of shellInput.slice(0, -1).split("\n")) {
          expect(Buffer.byteLength(line)).toBeLessThan(1024);
        }
        const output = NodeChildProcess.execFileSync(
          "/bin/sh",
          ["-c", shellInput.replaceAll("\r", "\n")],
          {
            encoding: "utf8",
          },
        );
        const expected = Array.from({ length: 160 }, (_, i) => `line-${i} café`).join("\n");
        expect(output).toMatch(
          new RegExp(`^${expected}\\n\\n__GOAT_SETUP_DONE___[0-9a-f]{32}:0\\n$`),
        );
      }),
    );
  });

  it.effect("drops whole escape sequences from output lines", () =>
    Effect.gen(function* () {
      const { outputLines, emit } = yield* setup();
      yield* emit({
        ...event,
        type: "output",
        data: "\x1b7\x1b[24;0fProgress: [ 40%]\x1b8\r\n\x1b%G\x1b#8\x1b[4:3mdone\x1bM\r\n",
      });
      expect(yield* Queue.takeAll(outputLines)).toEqual(["Progress: [ 40%]", "done"]);
    }),
  );

  it.effect("keeps emoji whole when capping a long output line or partial-line buffer", () =>
    Effect.gen(function* () {
      const { outputLines, emit } = yield* setup();
      yield* emit({ ...event, type: "output", data: `x${"🙂".repeat(250)}\r\n` });
      yield* emit({ ...event, type: "output", data: `${"🙂".repeat(2_100)}x` });
      yield* emit({ ...event, type: "output", data: "\r\n" });
      expect(yield* Queue.takeAll(outputLines)).toEqual([`x${"🙂".repeat(199)}`, "🙂".repeat(200)]);
    }),
  );

  it.effect("types into a quiet shell that has no line editor and completes at its prompt", () =>
    Effect.gen(function* () {
      const { writes, emit, completion } = yield* setup({
        command: "printf '%s\\n' 'setup-ready'\n".repeat(120),
      });
      yield* TestClock.adjust("3 seconds");
      const submitted = yield* Queue.take(writes);
      expect(submitted).toContain("setup-ready");
      expect(submitted).not.toContain("\x1b[200~");

      // A program the script ran left bracketed paste off; this shell's prompt never turns it on.
      const sentinel = submitted.match(/__GOAT_SETUP_DONE___[a-f0-9]+:/)?.[0];
      yield* emit({
        ...event,
        type: "output",
        data: `\x1b[?2004h\x1b[?2004l\r\n${sentinel}0\r\n$ `,
      });
      const done = yield* completion.pipe(Effect.forkChild({ startImmediately: true }));
      yield* TestClock.adjust("999 millis");
      expect(done.pollUnsafe()).toBeDefined();
    }),
  );

  it.effect.each([
    ["zsh", "\r\x1b[0m\x1b[27m\x1b[24m\x1b[J% \x1b[K", "\x1b[?1h\x1b=\x1b[?2004h"],
    ["bash", "\x1b[?2004h", "$ "],
    ["bash with a colored prompt", "\x1b[?2004h\x1b[0", "m$ "],
    ["bash with a window title", "\x1b[?2004h\x1b]0;~", "\x07$ "],
  ] as const)(
    "waits for a split %s prompt redraw before resolving completion",
    ([, firstWrite, lastWrite]) =>
      Effect.gen(function* () {
        const { writes, emit, completion } = yield* setup();
        yield* emit({ ...event, type: "output", data: `${firstWrite}${lastWrite}` });
        const sentinel = (yield* Queue.take(writes)).match(/__GOAT_SETUP_DONE___[a-f0-9]+:/)?.[0];
        yield* emit({ ...event, type: "output", data: `\x1b[?2004l\r\n\r\n${sentinel}0\r\n` });
        yield* emit({ ...event, type: "output", data: firstWrite });
        const done = yield* completion.pipe(Effect.forkChild({ startImmediately: true }));
        yield* TestClock.adjust("500 millis");
        expect(done.pollUnsafe()).toBeUndefined();
        yield* emit({ ...event, type: "output", data: lastWrite });
        expect(yield* Fiber.join(done)).toMatchObject({ exitCode: 0 });
      }),
  );

  it.effect("ignores line editor state restored from an earlier shell", () =>
    Effect.gen(function* () {
      const { writes, emit } = yield* setup({ history: "old run\r\n% \x1b[?2004h" });
      yield* emit({ ...event, type: "activity", hasRunningSubprocess: true, label: "fnm" });
      yield* TestClock.adjust("1 minute");
      expect(yield* Queue.size(writes)).toBe(0);
    }),
  );

  it.effect("forgets a busy startup child when the shell restarts", () =>
    Effect.gen(function* () {
      const { writes, emit } = yield* setup();
      yield* emit({ ...event, type: "activity", hasRunningSubprocess: true, label: "fnm" });
      yield* TestClock.adjust("1 minute");
      expect(yield* Queue.size(writes)).toBe(0);
      yield* emit({ ...event, type: "restarted", snapshot: openSnapshot("") });
      // The restart lands inside a quiet window, so the next full window decides.
      yield* TestClock.adjust("6 seconds");
      expect(yield* Queue.take(writes)).toContain("vp i");
    }),
  );

  it.effect("drops its terminal listeners when cancelled while the terminal opens", () =>
    Effect.gen(function* () {
      const opening = yield* Deferred.make<void>();
      const { start, listeners } = yield* makeHarness({ opening });
      const fiber = yield* Effect.forkChild(start);
      yield* Deferred.await(opening);
      expect(listeners.size).toBe(2);
      yield* Fiber.interrupt(fiber);
      expect(listeners.size).toBe(0);
    }),
  );

  it.effect.each([false, true])(
    "does not type into a shell that exits during startup (before shell lookup: %s)",
    (beforeShellLookup) =>
      Effect.gen(function* () {
        const { completion, writes, emit, listeners } = yield* setup(
          beforeShellLookup ? { shell: null } : {},
        );
        if (!beforeShellLookup) {
          yield* emit({ ...event, type: "exited", exitCode: 1, exitSignal: null });
        }
        expect(yield* completion).toMatchObject({ exitCode: null });
        yield* TestClock.adjust("1 minute");
        expect(yield* Queue.size(writes)).toBe(0);
        expect(listeners.size).toBe(0);
      }),
  );
});
