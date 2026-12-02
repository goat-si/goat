import { ProjectId, type ProjectScript } from "@goat/contracts";
import { splitsSurrogatePair } from "@goat/shared/assistantCitations";
import {
  checkProjectScript,
  projectScriptRuntimeEnv,
  projectScriptTerminalInput,
  resolveProjectScripts,
  settleProjectScript,
  setupProjectScript,
} from "@goat/shared/projectScripts";

import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import * as ServerSettings from "../serverSettings.ts";
import * as TerminalManager from "../terminal/Manager.ts";
import { withoutBindingCheck } from "../terminal/TerminalThreadWorktree.ts";
import * as ProjectService from "./ProjectService.ts";
import * as GoatProjectFileLoader from "./GoatProjectFileLoader.ts";
import { makeSetupScriptResolver } from "./projectSetupScripts.ts";

export interface ProjectSetupScriptRunnerResultNoScript {
  readonly status: "no-script";
}

export interface ProjectSetupScriptRunnerResultStarted {
  readonly status: "started";
  readonly scriptId: string;
  readonly scriptName: string;
  readonly scriptCommand: string;
  readonly terminalId: string;
  readonly cwd: string;
  readonly async: boolean;
  /** Null exit code means the terminal exited or closed before the sentinel. */
  readonly completion?: Effect.Effect<ProjectSetupScriptCompletion>;
}

export interface ProjectSetupScriptCompletion {
  readonly exitCode: number | null;
  readonly durationMs: number;
}

export interface ProjectSetupScriptOutputLine {
  readonly line: string;
}

export type ProjectSetupScriptRunnerResult =
  | ProjectSetupScriptRunnerResultNoScript
  | ProjectSetupScriptRunnerResultStarted;

export interface ProjectSetupScriptRunnerInput {
  readonly threadId: string;
  readonly projectId?: string;
  readonly projectCwd?: string;
  readonly worktreePath: string;
  readonly preferredTerminalId?: string;
  readonly trigger?: "setup" | "settle" | "check";
  /**
   * Runs the script in the shared checkout at this path instead of a thread worktree;
   * `worktreePath` then only labels errors.
   */
  readonly cwd?: string;
  readonly project?: {
    readonly id: ProjectId;
    readonly workspaceRoot: string;
    readonly scripts: ReadonlyArray<ProjectScript>;
  };
  readonly observeCompletion?: {
    readonly onOutputLine?: (line: string) => Effect.Effect<void>;
  };
  /**
   * Starts the script in a new shell even when this terminal already runs one: a restored worktree
   * is a new folder at the old path, and a live shell there still sits in the removed one.
   */
  readonly freshShell?: boolean;
}

export class ProjectSetupScriptOperationError extends Schema.TaggedError<ProjectSetupScriptOperationError>()(
  "ProjectSetupScriptOperationError",
  {
    threadId: Schema.String,
    projectId: Schema.optional(Schema.String),
    projectCwd: Schema.optional(Schema.String),
    worktreePath: Schema.String,
    operation: Schema.Literals(["resolveProject", "readSettings", "openTerminal"]),
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Project setup script operation '${this.operation}' failed for thread '${this.threadId}' in '${this.worktreePath}'.`;
  }
}

export class ProjectSetupScriptProjectNotFoundError extends Schema.TaggedError<ProjectSetupScriptProjectNotFoundError>()(
  "ProjectSetupScriptProjectNotFoundError",
  {
    threadId: Schema.String,
    projectId: Schema.optional(Schema.String),
    projectCwd: Schema.optional(Schema.String),
    worktreePath: Schema.String,
  },
) {
  override get message(): string {
    return `Project was not found for setup script execution for thread '${this.threadId}' in '${this.worktreePath}'.`;
  }
}

export class ProjectSetupScriptUnsupportedShellError extends Schema.TaggedError<ProjectSetupScriptUnsupportedShellError>()(
  "ProjectSetupScriptUnsupportedShellError",
  { shell: Schema.String },
) {
  override get message(): string {
    return "Project script completion is not supported in cmd.exe. Install PowerShell and retry.";
  }
}

export const ProjectSetupScriptRunnerError = Schema.Union([
  ProjectSetupScriptOperationError,
  ProjectSetupScriptProjectNotFoundError,
  ProjectSetupScriptUnsupportedShellError,
]);
export type ProjectSetupScriptRunnerError = typeof ProjectSetupScriptRunnerError.Type;

export class ProjectSetupScriptRunner extends Context.Service<
  ProjectSetupScriptRunner,
  {
    readonly runForThread: (
      input: ProjectSetupScriptRunnerInput,
    ) => Effect.Effect<ProjectSetupScriptRunnerResult, ProjectSetupScriptRunnerError>;
  }
>()("goat/project/ProjectSetupScriptRunner") {}

/** @public */
// Random per-run tokens prevent script output from spoofing completion.
const COMPLETION_SENTINEL_PREFIX = "__GOAT_SETUP_DONE__";
const OUTPUT_LINE_MAX_LENGTH = 400;
const PARTIAL_LINE_MAX_LENGTH = 4_096;

function completionSentinel(token: string): string {
  return `${COMPLETION_SENTINEL_PREFIX}_${token}:`;
}

function completionSentinelPattern(token: string): RegExp {
  return new RegExp(`${COMPLETION_SENTINEL_PREFIX}_${token}:(-?\\d+)`);
}

// ECMA-48: CSI, OSC, then any other escape as intermediates (0x20-0x2F) and one final byte.
// An escape still open at the end continues in the next write, so none of it is text yet.
function stripTerminalControl(text: string): string {
  return text
    .replace(
      /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b(?:\[[0-?]*[ -/]*|\][^\x07\x1b]*\x1b?|[ -/]*)$|\x1b[ -/]*[0-~]/g,
      "",
    )
    .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, "");
}

// Line editors (zsh, fish, nu, bash 5.1+) enable bracketed paste when they start reading a command.
const BRACKETED_PASTE_ON = "\x1b[?2004h";
const BRACKETED_PASTE_OFF = "\x1b[?2004l";
// Longer than one subprocess poll plus its ps timeout, so a startup prompt is seen as busy first.
const SHELL_QUIET_FALLBACK = "3 seconds";
// The restart contract requires a size; these are the terminal manager's own defaults, and the open
// that follows keeps the size an attached viewer sets.
const FRESH_SHELL_COLS = 120;
const FRESH_SHELL_ROWS = 30;

function lineEditorReading(text: string, previous: boolean): boolean {
  const on = text.lastIndexOf(BRACKETED_PASTE_ON);
  const off = text.lastIndexOf(BRACKETED_PASTE_OFF);
  return on === off ? previous : on > off;
}

type CompletionShell = "posix" | "fish" | "nushell" | "powershell";

function resolveCompletionShell(shell: string): CompletionShell | null {
  const name = (shell.split(/[/\\]/).at(-1) ?? shell).toLowerCase().replace(/\.exe$/, "");
  if (name === "cmd") return null;
  if (name === "fish") return "fish";
  if (name === "nu") return "nushell";
  if (name === "pwsh" || name === "powershell") return "powershell";
  return "posix";
}

const utf8 = new TextEncoder();
// Canonical TTY input (before a line editor starts reading) caps a line below 1 KiB on Linux.
const POSIX_MAX_LINE_BYTES = 1_023;
const POSIX_APPEND = '__goat_command="$__goat_command"';

function encodePosixScript(text: string): string {
  let encoded = "";
  for (const character of text) {
    const code = character.charCodeAt(0);
    if (character === "'") {
      encoded += "'\\''";
    } else if (character === "\\" || code <= 0x1f || code === 0x7f) {
      encoded += `\\0${code.toString(8).padStart(3, "0")}`;
    } else {
      encoded += character;
    }
  }
  return encoded;
}

// Line editors run each submitted line on its own, so every line must be a complete command.
function wrapPosixCommand(command: string, sentinel: string): string {
  const normalized = command.replace(/\r\n/g, "\n");
  // The `_` suffix keeps trailing newlines; the subshell contains exits and syntax errors.
  const evaluate = (payload: string) =>
    `( __goat_command=$(printf '%b_' ${payload}); eval "\${__goat_command%_}" ); printf '\\n${sentinel}%s\\n' "$?"`;
  const inline = evaluate(`'${encodePosixScript(normalized)}'`);
  if (utf8.encode(` ${inline}\r`).byteLength <= POSIX_MAX_LINE_BYTES) return inline;

  const maxChunkBytes = POSIX_MAX_LINE_BYTES - utf8.encode(` ${POSIX_APPEND}''\r`).byteLength;
  const lines: string[] = [];
  let prefix = "__goat_command=";
  let chunk = "";
  let chunkBytes = 0;
  for (const character of normalized) {
    const encoded = encodePosixScript(character);
    const bytes = utf8.encode(encoded).byteLength;
    if (chunkBytes + bytes > maxChunkBytes) {
      lines.push(`${prefix}'${chunk}'`);
      prefix = POSIX_APPEND;
      chunk = "";
      chunkBytes = 0;
    }
    chunk += encoded;
    chunkBytes += bytes;
  }
  lines.push(`${prefix}'${chunk}'`, `${evaluate('"$__goat_command"')}; unset __goat_command`);
  // The leading space gives every line the history suppression a short command gets.
  return lines.join("\r ");
}

function wrapCommandForCompletion(
  command: string,
  shell: CompletionShell,
  sentinel: string,
): string {
  const body = command.replace(/\r?\n/g, "\r");
  switch (shell) {
    case "powershell":
      return `$global:LASTEXITCODE = $null; & {\r${body}\r}; if ($null -ne $LASTEXITCODE) { $__goatc = $LASTEXITCODE } elseif ($?) { $__goatc = 0 } else { $__goatc = 1 }; Write-Host "${sentinel}$__goatc"`;
    case "fish":
      return `begin\r${body}\rend; printf '\\n${sentinel}%s\\n' $status`;
    case "nushell": {
      const escaped = command.replace(/["\\\x00-\x1f]/g, (char) =>
        char === '"' || char === "\\" ? `\\${char}` : `\\u{${char.charCodeAt(0).toString(16)}}`,
      );
      // Nu resolves imports before running cd; source a file rooted in the worktree.
      return [
        "$env.LAST_EXIT_CODE = 0",
        "let __goatf = try { mktemp --tmpdir-path $env.GOAT_WORKTREE_PATH --suffix .nu .goat-setup-XXXXXXXX } catch {|e| print -e $e.msg; null }",
        `if $__goatf == null { $env.LAST_EXIT_CODE = 1 } else { try { [$"rm --permanent ($__goatf | to nuon)" "${escaped}"] | str join (char newline) | save --force --raw $__goatf; ^$nu.current-exe --login --commands $"cd $env.GOAT_WORKTREE_PATH; source ($__goatf | to nuon)" } catch {|e| if $e != null and $e.exit_code? == null { print -e $e.msg }; if $env.LAST_EXIT_CODE == 0 { $env.LAST_EXIT_CODE = 1 } } }`,
        "let __goatc = $env.LAST_EXIT_CODE",
        "try { if $__goatf != null and ($__goatf | path exists) { rm --permanent $__goatf } } catch {|e| print -e $e.msg }",
        `print $"\\n${sentinel}($__goatc)"`,
      ].join("; ");
    }
    case "posix":
      return wrapPosixCommand(command, sentinel);
  }
}

/** @public */
export const make = Effect.gen(function* () {
  const projects = yield* ProjectService.ProjectService;
  const terminalManager = yield* TerminalManager.TerminalManager;
  const serverSettings = yield* ServerSettings.ServerSettingsService;
  const resolveSetupProjectScripts = yield* makeSetupScriptResolver;
  const random = yield* SecureRandom.SecureRandom;
  const serviceScope = yield* Effect.scope;
  // Runs of a terminal still waiting to type, by thread and terminal; an entry lives while one does.
  const pendingRuns = new Map<string, { generation: number; alive: number }>();

  const observeTerminalCompletion = Effect.fn("ProjectSetupScriptRunner.observeTerminalCompletion")(
    function* (input: {
      readonly threadId: string;
      readonly terminalId: string;
      readonly sentinel: string;
      readonly sentinelPattern: RegExp;
      /** The shell echoes typed input; lines ending with these are the wrapper, not output. */
      readonly echoedWrapperLines: ReadonlyArray<string>;
      readonly onOutputLine: ((line: string) => Effect.Effect<void>) | undefined;
      /** Whether a fresh-shell run has superseded this one. */
      readonly superseded: () => boolean;
    }) {
      const startedAtMs = yield* Clock.currentTimeMillis;
      const done = yield* Deferred.make<ProjectSetupScriptCompletion>();
      // Wait for the prompt redraw; closing earlier mistakes it for activity and preserves an idle shell.
      // A line editor's redraw also needs bracketed paste back on: zsh enables it after drawing the
      // prompt, bash before it, often in a separate write.
      const promptReturned = yield* Deferred.make<void>();
      let lineBuffer = "";
      let settled = false;
      let written = false;
      let replaced = false;
      let lineEditor = false;
      let reading = false;
      let carry = "";

      const settle = (exitCode: number | null) =>
        Effect.suspend(() => {
          if (settled) return Effect.void;
          settled = true;
          return Clock.currentTimeMillis.pipe(
            Effect.flatMap((nowMs) =>
              Deferred.succeed(done, { exitCode, durationMs: nowMs - startedAtMs }),
            ),
            Effect.asVoid,
          );
        });

      const handleLine = (rawLine: string) =>
        Effect.suspend(() => {
          const sentinel = input.sentinelPattern.exec(rawLine);
          if (sentinel) {
            const parsed = Number(sentinel[1]);
            return settle(Number.isFinite(parsed) ? parsed : null);
          }
          const cleaned = stripTerminalControl(rawLine).trimEnd();
          if (
            cleaned.length === 0 ||
            cleaned.includes(input.sentinel) ||
            input.echoedWrapperLines.some((echoed) => cleaned.endsWith(echoed)) ||
            input.onOutputLine === undefined
          ) {
            return Effect.void;
          }
          return input.onOutputLine(
            cleaned.slice(
              0,
              splitsSurrogatePair(cleaned, OUTPUT_LINE_MAX_LENGTH)
                ? OUTPUT_LINE_MAX_LENGTH - 1
                : OUTPUT_LINE_MAX_LENGTH,
            ),
          );
        });

      const unsubscribe = yield* terminalManager.subscribe((event) => {
        if (event.threadId !== input.threadId || event.terminalId !== input.terminalId) {
          return Effect.void;
        }
        if (event.type === "output") {
          if (replaced) return Effect.void;
          const text = carry + event.data;
          carry = text.slice(-(BRACKETED_PASTE_ON.length - 1));
          reading = lineEditorReading(text, reading);
          lineBuffer += event.data;
          // Bare CR redraws progress in place; split redraws instead of growing one line.
          const lines = lineBuffer.split(/\r\n|\r|\n/);
          lineBuffer = lines.pop() ?? "";
          // Bound newline-free output; the sentinel has its own line, so retaining the tail is safe.
          if (lineBuffer.length > PARTIAL_LINE_MAX_LENGTH) {
            const start = lineBuffer.length - PARTIAL_LINE_MAX_LENGTH;
            lineBuffer = lineBuffer.slice(
              splitsSurrogatePair(lineBuffer, start) ? start + 1 : start,
            );
          }
          return Effect.forEach(lines, handleLine, { discard: true }).pipe(
            Effect.andThen(
              Effect.suspend(() =>
                settled && (reading || !lineEditor) && stripTerminalControl(lineBuffer).length > 0
                  ? Deferred.succeed(promptReturned, undefined).pipe(Effect.asVoid)
                  : Effect.void,
              ),
            ),
          );
        }
        // A restart ends a run whose command was already typed, or one a fresh-shell run superseded;
        // the new shell's output is not its.
        if (event.type === "restarted" && (written || input.superseded())) replaced = true;
        if (event.type === "exited" || event.type === "closed" || replaced) {
          return settle(null).pipe(Effect.andThen(Deferred.succeed(promptReturned, undefined)));
        }
        return Effect.void;
      });

      const completion = Deferred.await(done).pipe(
        // A shell with an empty prompt never prints one; do not wait forever.
        Effect.tap(() => Deferred.await(promptReturned).pipe(Effect.timeoutOption("1 second"))),
        Effect.ensuring(Effect.sync(() => unsubscribe())),
      );
      // A startup prompt waits for input on a line that has no newline yet.
      const flushPartialLine = Effect.suspend(() => {
        const partial = lineBuffer;
        lineBuffer = "";
        return handleLine(partial);
      });
      const abandon = settle(null).pipe(
        Effect.andThen(Deferred.succeed(promptReturned, undefined)),
      );
      const markWritten = Effect.sync(() => {
        written = true;
      });
      // Programs the script runs can toggle bracketed paste too, so only the startup prompt decides.
      const expectLineEditor = Effect.sync(() => {
        lineEditor = true;
      });
      return { completion, unsubscribe, flushPartialLine, abandon, markWritten, expectLineEditor };
    },
  );

  // Input typed during shell startup can be read by an rc-file prompt (fnm, nvm) instead of the
  // shell, which loses the command. Subscribe before the open (after a fresh shell's restart) so no
  // activity of the shell this run types into is missed.
  const watchShellReadiness = Effect.fn("ProjectSetupScriptRunner.watchShellReadiness")(
    function* (input: {
      readonly threadId: string;
      readonly terminalId: string;
      readonly onStartupPrompt: Effect.Effect<void>;
    }) {
      const outcome = yield* Deferred.make<"ready" | "exited">();
      let reading = false;
      let carry = "";
      let busy = false;
      let activity = 0;
      const unsubscribe = yield* terminalManager.subscribe((event) => {
        if (event.threadId !== input.threadId || event.terminalId !== input.terminalId) {
          return Effect.void;
        }
        activity += 1;
        // A new shell process starts idle; the manager resets its subprocess state without an event.
        // A run still waiting for its prompt carries on into a restarted shell (a person restarting
        // the setup terminal past a stuck rc-file prompt still gets setup).
        if (event.type === "started" || event.type === "restarted") {
          busy = false;
          reading = false;
          carry = "";
        }
        if (event.type === "activity") busy = event.hasRunningSubprocess;
        if (event.type === "output") {
          const text = carry + event.data;
          carry = text.slice(-(BRACKETED_PASTE_ON.length - 1));
          reading = lineEditorReading(text, reading);
        }
        if (event.type === "exited" || event.type === "closed") {
          return Deferred.succeed(outcome, "exited").pipe(Effect.asVoid);
        }
        return reading ? Deferred.succeed(outcome, "ready").pipe(Effect.asVoid) : Effect.void;
      });
      // A startup prompt runs as a child process, so a busy shell keeps waiting for the user.
      const quiet = Effect.gen(function* () {
        while (true) {
          const seen = activity;
          yield* Effect.sleep(SHELL_QUIET_FALLBACK);
          if (activity !== seen) continue;
          if (!busy) return "quiet" as const;
          yield* input.onStartupPrompt;
        }
      });
      // Restored history can hold a previous shell's line editor state, so only live output counts.
      const wait = Deferred.await(outcome).pipe(Effect.raceFirst(quiet));
      return { wait, unsubscribe };
    },
  );

  const runForThread: ProjectSetupScriptRunner["Service"]["runForThread"] = Effect.fn(
    "ProjectSetupScriptRunner.runForThread",
  )(function* (input) {
    const errorContext = {
      threadId: input.threadId,
      worktreePath: input.worktreePath,
      ...(input.projectId === undefined ? {} : { projectId: input.projectId }),
      ...(input.projectCwd === undefined ? {} : { projectCwd: input.projectCwd }),
    };
    const suppliedProject = input.project;
    const projectById =
      suppliedProject ??
      (input.projectId
        ? yield* projects.getById(ProjectId.make(input.projectId)).pipe(
            Effect.map(Option.getOrUndefined),
            Effect.mapError(
              (cause) =>
                new ProjectSetupScriptOperationError({
                  ...errorContext,
                  operation: "resolveProject",
                  cause,
                }),
            ),
          )
        : null);
    const project =
      suppliedProject ??
      projectById ??
      (input.projectCwd
        ? yield* projects.getByWorkspaceRoot(input.projectCwd).pipe(
            Effect.map(Option.getOrUndefined),
            Effect.mapError(
              (cause) =>
                new ProjectSetupScriptOperationError({
                  ...errorContext,
                  operation: "resolveProject",
                  cause,
                }),
            ),
          )
        : null);

    if (!project) {
      return yield* new ProjectSetupScriptProjectNotFoundError(errorContext);
    }

    const settings = yield* serverSettings.getSettings.pipe(
      Effect.mapError(
        (cause) =>
          new ProjectSetupScriptOperationError({
            ...errorContext,
            operation: "readSettings",
            cause,
          }),
      ),
    );
    const trigger = input.trigger ?? "setup";
    const scripts =
      trigger === "setup"
        ? yield* resolveSetupProjectScripts(
            settings,
            project,
            input.cwd ?? input.worktreePath,
          ).pipe(
            Effect.mapError(
              (cause) =>
                new ProjectSetupScriptOperationError({
                  ...errorContext,
                  operation: "resolveProject",
                  cause,
                }),
            ),
          )
        : resolveProjectScripts(settings, project);
    const script =
      trigger === "settle"
        ? settleProjectScript(scripts)
        : trigger === "check"
          ? checkProjectScript(scripts)
          : setupProjectScript(scripts);
    if (!script) {
      return {
        status: "no-script",
      } as const;
    }

    // Earlier settle shells may still run foreground programs; do not type resumed settles into them.
    const terminalId =
      input.preferredTerminalId ??
      (trigger === "settle" || trigger === "check"
        ? `${trigger}-${script.id}-${(yield* random.uuidV4().pipe(Effect.orDie)).slice(0, 8)}`
        : `setup-${script.id}`);
    const cwd = input.cwd ?? input.worktreePath;
    const threadWorktreePath = input.cwd === undefined ? input.worktreePath : null;
    const env = {
      ...projectScriptRuntimeEnv({
        project: { cwd: project.workspaceRoot },
        worktreePath: threadWorktreePath,
      }),
      // Before client attachment, truecolor probes wait for terminal replies nobody can send.
      COLORTERM: "",
    };
    const shellEnv = { ...env, NO_COLOR: "1", FORCE_COLOR: "0" };
    const runKey = `${input.threadId}\u0000${terminalId}`;
    // A fresh shell supersedes earlier runs that have not typed: in the new shell they could finish
    // first and close it before this run types. A person's restart supersedes nothing.
    if (input.freshShell === true) {
      const earlier = pendingRuns.get(runKey);
      if (earlier !== undefined) earlier.generation += 1;
    }
    // Restarted before the watchers subscribe, so the old shell's end settles nothing of this run;
    // a prompt the new shell printed before them is covered by the readiness watcher's quiet fallback.
    if (input.freshShell === true)
      yield* withoutBindingCheck(
        terminalManager.restart({
          threadId: input.threadId,
          terminalId,
          cwd,
          worktreePath: threadWorktreePath,
          cols: FRESH_SHELL_COLS,
          rows: FRESH_SHELL_ROWS,
          env: shellEnv,
        }),
      ).pipe(
        Effect.mapError(
          (cause) =>
            new ProjectSetupScriptOperationError({
              ...errorContext,
              operation: "openTerminal",
              cause,
            }),
        ),
      );
    const observe = input.observeCompletion;
    const completionToken = observe ? (yield* random.uuidV4()).replaceAll("-", "") : null;
    // Registered before the open: an open that waits for a folder a restore holds comes back with the
    // restore's shell, and a fresh run's restart must supersede it too.
    const pending = pendingRuns.get(runKey) ?? { generation: 0, alive: 0 };
    pendingRuns.set(runKey, pending);
    pending.alive += 1;
    const generation = pending.generation;
    const release = Effect.sync(() => {
      pending.alive -= 1;
      if (pending.alive === 0) pendingRuns.delete(runKey);
    });
    const echoedWrapperLines: string[] = [];
    // Subscribe before the open (after a fresh shell's restart) so neither the shell's startup
    // activity nor the sentinel can race the listeners.
    const observed =
      observe && completionToken
        ? yield* observeTerminalCompletion({
            threadId: input.threadId,
            terminalId,
            sentinel: completionSentinel(completionToken),
            sentinelPattern: completionSentinelPattern(completionToken),
            echoedWrapperLines,
            onOutputLine: observe.onOutputLine,
            superseded: () => pending.generation !== generation,
          })
        : undefined;
    const readiness = yield* watchShellReadiness({
      threadId: input.threadId,
      terminalId,
      onStartupPrompt: observed?.flushPartialLine ?? Effect.void,
    });
    const { completionShell, commandLine } = yield* Effect.gen(function* () {
      // Setup may open before its thread is bound to this worktree, as a pull request's does.
      const shell = yield* withoutBindingCheck(
        terminalManager.open({
          threadId: input.threadId,
          terminalId,
          stopOnSettle: script.stopOnSettle ?? false,
          cwd,
          worktreePath: threadWorktreePath,
          env: shellEnv,
        }),
      ).pipe(
        Effect.andThen(() =>
          terminalManager
            .getShell({ threadId: input.threadId, terminalId })
            .pipe(Effect.catchTags({ TerminalNotRunningError: () => Effect.succeed(null) })),
        ),
        Effect.mapError(
          (cause) =>
            new ProjectSetupScriptOperationError({
              ...errorContext,
              operation: "openTerminal",
              cause,
            }),
        ),
      );
      if (shell === null) {
        yield* observed?.abandon ?? Effect.void;
        return { completionShell: null, commandLine: null };
      }
      const completionShell = resolveCompletionShell(shell);
      let commandLine = script.command;
      if (observe && completionToken) {
        if (completionShell === null) {
          yield* terminalManager.closeIdle({ threadId: input.threadId, terminalId });
          return yield* new ProjectSetupScriptUnsupportedShellError({ shell });
        }
        commandLine = wrapCommandForCompletion(
          script.command,
          completionShell,
          completionSentinel(completionToken),
        );
      }
      echoedWrapperLines.push(...commandLine.split("\r").filter((line) => line.length > 0));
      return { completionShell, commandLine };
    }).pipe(
      Effect.onError(() =>
        Effect.sync(() => {
          observed?.unsubscribe();
          readiness.unsubscribe();
        }).pipe(Effect.andThen(release)),
      ),
    );

    // Return once the terminal exists so callers can show it while a startup prompt waits.
    // PowerShell and cmd have no line-editor signal.
    yield* (
      completionShell === "powershell" || completionShell === null
        ? Effect.succeed("ready" as const)
        : readiness.wait.pipe(
            Effect.tap((shell) =>
              shell === "ready" ? (observed?.expectLineEditor ?? Effect.void) : Effect.void,
            ),
          )
    ).pipe(
      Effect.flatMap((shell) =>
        shell === "exited" || commandLine === null
          ? Effect.void
          : pending.generation !== generation
            ? (observed?.abandon ?? Effect.void)
            : // Marked first: a restart before the write lands must not leave this run waiting.
              (observed?.markWritten ?? Effect.void).pipe(
                Effect.andThen(
                  terminalManager.write({
                    threadId: input.threadId,
                    terminalId,
                    data: projectScriptTerminalInput(
                      shell === "ready" && completionShell === "posix" && commandLine.includes("\r")
                        ? `\x1b[200~${commandLine.replaceAll("\r", "\n")}\x1b[201~`
                        : commandLine,
                    ),
                  }),
                ),
              ),
      ),
      Effect.catchCause((cause) =>
        Effect.logWarning("project script command was not written", {
          ...errorContext,
          terminalId,
          cause,
        }).pipe(Effect.andThen(observed?.abandon ?? Effect.void)),
      ),
      Effect.ensuring(Effect.sync(() => readiness.unsubscribe())),
      Effect.ensuring(release),
      Effect.forkIn(serviceScope),
    );

    const completion = observed?.completion.pipe(
      Effect.tap(({ exitCode }) => {
        if (exitCode !== 0) return Effect.void;
        // Nothing closes a settle shell later, so a prompt hook still running (a git prompt)
        // must not fail an idle check and leave it holding the settled worktree.
        if (trigger === "settle") {
          return terminalManager.close({ threadId: input.threadId, terminalId }).pipe(
            Effect.catch((error) =>
              Effect.logWarning("failed to close settle script terminal", {
                ...errorContext,
                terminalId,
                error: error.message,
              }),
            ),
          );
        }
        return terminalManager.closeIdle({ threadId: input.threadId, terminalId });
      }),
    );

    return {
      status: "started",
      scriptId: script.id,
      scriptName: script.name,
      scriptCommand: script.command,
      terminalId,
      cwd,
      async: script.async !== false,
      ...(completion ? { completion } : {}),
    } as const;
  });

  return ProjectSetupScriptRunner.of({ runForThread });
});

export const layer = Layer.effect(ProjectSetupScriptRunner, make).pipe(
  Layer.provide(GoatProjectFileLoader.layer),
);
