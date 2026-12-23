// face-state.json: which face a bot shows, answered by the real function the web app uses
// (packages/goat2-client/runtime/goatBot/face.ts), so the Rust copy can be checked against it.
import { advanceGoatBotFace, goatBotFace, type GoatBotFaceInput, type GoatBotFaceShell, type GoatBotFaceTrack } from "@goat2/client/runtime/goatBot/face";
import * as DateTime from "effect/DateTime";

/** The shell fields the function reads, with times in ms since 1970. */
interface Shell {
  readonly activityRunStatus: GoatBotFaceShell["activityRunStatus"];
  readonly latestRunStartHeld: boolean;
  readonly pendingRuntimeRequest: { readonly kind: string; readonly blocking: boolean | null } | null;
  readonly latestRunCompletedAt: number | null;
  readonly status: GoatBotFaceShell["status"];
  readonly latestVisibleMessageAt: number | null;
  readonly latestUserMessageAt: number | null;
  readonly createdAt: number;
}

interface Input {
  readonly activity: "reading" | "working" | null;
  readonly waitingCount: number;
  readonly connecting: boolean;
  readonly shell: Shell | null;
  readonly tasks: {
    readonly waiting: number;
    readonly active: number;
    readonly ended: { readonly status: "completed" | "failed" | "cancelled"; readonly at: number } | null;
  } | null;
}

type Step = readonly [now: number, input: Input];

const T = 1_800_000_000_000;
const HOUR = 3_600_000;
const NONE: Input = { activity: null, waitingCount: 0, connecting: false, shell: null, tasks: null };
const SHELL: Shell = {
  activityRunStatus: null,
  latestRunStartHeld: false,
  pendingRuntimeRequest: null,
  latestRunCompletedAt: null,
  status: "idle",
  latestVisibleMessageAt: null,
  latestUserMessageAt: null,
  createdAt: T - 60_000,
};
const shell = (change: Partial<Shell>, input: Partial<Input> = {}): Input => ({ ...NONE, ...input, shell: { ...SHELL, ...change } });
const tasks = (change: Partial<NonNullable<Input["tasks"]>>, input: Partial<Input> = {}): Input => ({
  ...NONE,
  ...input,
  tasks: { waiting: 0, active: 0, ended: null, ...change },
});
const WORKING = shell({ activityRunStatus: "running" });
const IDLE = shell({});
const FAILED = shell({ status: "failed", latestRunCompletedAt: T - 5_000 });
const WAITING = shell({ pendingRuntimeRequest: { kind: "user_input", blocking: true } });
const DONE = shell({ status: "completed", latestRunCompletedAt: T });

const one = (name: string, input: Input, now = T) => ({ name, steps: [[now, input] as Step] });

const CASES: readonly { readonly name: string; readonly steps: readonly Step[] }[] = [
  one("nothing known is idle", NONE),
  one("a new conversation is idle until it sleeps", IDLE),
  one("a count of waiting tasks waits", { ...NONE, waitingCount: 2 }),
  one("a held run start waits", shell({ activityRunStatus: "starting", latestRunStartHeld: true })),
  one("a starting run that is not held works", shell({ activityRunStatus: "starting" })),
  one("a held flag on a running run works", shell({ activityRunStatus: "running", latestRunStartHeld: true })),
  one("a waiting task waits", tasks({ waiting: 1, active: 1 })),
  one("a blocking request waits", WAITING),
  one("a request that does not say waits", shell({ pendingRuntimeRequest: { kind: "user_input", blocking: null } })),
  one("a request that does not block works", shell({ activityRunStatus: "running", pendingRuntimeRequest: { kind: "user_input", blocking: false } })),
  one("a tool call request works", shell({ activityRunStatus: "running", pendingRuntimeRequest: { kind: "dynamic_tool_call", blocking: true } })),
  one("waiting beats failed", { ...FAILED, waitingCount: 1 }),
  one("failed", FAILED),
  one("failed with no end time", shell({ status: "failed" })),
  one("a message at the end time keeps failed", shell({ status: "failed", latestRunCompletedAt: T - 5_000, latestUserMessageAt: T - 5_000 })),
  one("a newer message clears failed", shell({ status: "failed", latestRunCompletedAt: T - 5_000, latestUserMessageAt: T - 4_999 })),
  one("a newer visible message clears failed", shell({ status: "failed", latestRunCompletedAt: T - 5_000, latestVisibleMessageAt: T - 1 })),
  one("a failed task", tasks({ ended: { status: "failed", at: T - 9_000 } })),
  one("a newer person message clears a failed task", shell({ latestUserMessageAt: T - 1_000 }, { tasks: { waiting: 0, active: 0, ended: { status: "failed", at: T - 9_000 } } })),
  one("a newer bot message keeps a failed task", shell({ latestVisibleMessageAt: T - 1_000 }, { tasks: { waiting: 0, active: 0, ended: { status: "failed", at: T - 9_000 } } })),
  one("failed beats reading", { ...FAILED, activity: "reading" }),
  one("reading beats working", { ...WORKING, activity: "reading" }),
  one("working from the open conversation", { ...NONE, activity: "working" }),
  one("an active task works", tasks({ active: 1 })),
  one("working beats connecting", { ...WORKING, connecting: true }),
  one("connecting", { ...IDLE, connecting: true }),
  one("connecting beats finished", { ...DONE, connecting: true }),
  { name: "finished lasts four seconds", steps: [[T, DONE], [T + 3_999, DONE], [T + 4_000, DONE]] },
  one("a run that ends in the future is not finished yet", DONE, T - 1),
  { name: "a finished task", steps: [[T + 500, tasks({ ended: { status: "completed", at: T } })], [T + 4_500, tasks({ ended: { status: "completed", at: T } })]] },
  one("a cancelled task is idle", tasks({ ended: { status: "cancelled", at: T - 1_000 } })),
  one("the newer of run and task counts for finished", shell({ status: "completed", latestRunCompletedAt: T - 10_000 }, { tasks: { waiting: 0, active: 0, ended: { status: "completed", at: T - 1_000 } } })),
  {
    name: "sleeps after two hours",
    steps: [[T - 60_000 + 2 * HOUR - 1, IDLE], [T - 60_000 + 2 * HOUR, IDLE], [T + 9 * HOUR, IDLE]],
  },
  one("a later message moves the sleep", shell({ latestUserMessageAt: T, latestVisibleMessageAt: T + 5_000 }), T + 2 * HOUR),
  one("an ended task moves the sleep", shell({}, { tasks: { waiting: 0, active: 0, ended: { status: "cancelled", at: T + 1_000 } } }), T + 2 * HOUR),
  { name: "a face stays 1.2 seconds", steps: [[T, IDLE], [T + 100, WORKING], [T + 400, IDLE], [T + 1_299, IDLE], [T + 1_300, IDLE]] },
  { name: "a quick there and back never leaves the face", steps: [[T, IDLE], [T + 100, WORKING], [T + 300, { ...IDLE, activity: "reading" }], [T + 600, WORKING], [T + 1_400, WORKING]] },
  { name: "the first face shows at once and holds nothing", steps: [[T, WORKING], [T, IDLE]] },
  { name: "waiting and failed skip the hold", steps: [[T, IDLE], [T + 10, WORKING], [T + 20, WAITING], [T + 30, FAILED], [T + 40, WORKING], [T + 1_230, WORKING]] },
  { name: "working, finished, idle, asleep", steps: [[T - 9_000, WORKING], [T, DONE], [T + 1_000, DONE], [T + 4_000, DONE], [T + 2 * HOUR - 1, DONE], [T + 2 * HOUR, DONE]] },
  { name: "finished inside a hold shows late", steps: [[T - 900, IDLE], [T - 800, WORKING], [T, DONE], [T + 400, DONE], [T + 4_000, DONE]] },
];

const time = (ms: number | null) => (ms === null ? null : DateTime.makeUnsafe(ms));

function real(input: Input): GoatBotFaceInput {
  const { activity, waitingCount, connecting, tasks } = input;
  return {
    activity: activity === null ? null : { state: activity },
    waitingCount,
    connecting,
    tasks: tasks === null ? null : { ...tasks, activeSince: null },
    shell:
      input.shell === null
        ? null
        : ({
            activityRunStatus: input.shell.activityRunStatus,
            latestRunStartHeld: input.shell.latestRunStartHeld,
            pendingRuntimeRequest:
              input.shell.pendingRuntimeRequest === null
                ? null
                : {
                    kind: input.shell.pendingRuntimeRequest.kind,
                    ...(input.shell.pendingRuntimeRequest.blocking === null ? {} : { blocking: input.shell.pendingRuntimeRequest.blocking }),
                  },
            latestRunCompletedAt: time(input.shell.latestRunCompletedAt),
            status: input.shell.status,
            latestVisibleMessage: input.shell.latestVisibleMessageAt === null ? null : { updatedAt: time(input.shell.latestVisibleMessageAt) },
            latestUserMessageAt: time(input.shell.latestUserMessageAt),
            createdAt: time(input.shell.createdAt),
          } as unknown as GoatBotFaceShell),
  };
}

export function stateFixtureText(): string {
  const rows = CASES.map(({ name, steps }) => {
    let track: GoatBotFaceTrack | null = null;
    const lines = steps.map(([now, input]) => {
      const wanted = goatBotFace(real(input), now);
      track = advanceGoatBotFace(track, real(input), now);
      const expect = {
        wanted: wanted.state,
        changesAt: wanted.changesAt,
        shown: track.hold.shown,
        lockedUntil: track.hold.lockedUntil,
        wakeAt: track.wakeAt,
      };
      return "    " + JSON.stringify({ now, input, expect });
    });
    return "  { " + JSON.stringify("name") + ": " + JSON.stringify(name) + ', "steps": [\n' + lines.join(",\n") + "\n  ] }";
  });
  const about =
    "Each case starts with no face. Every step gives goatBotFace (wanted, changesAt) and then advanceGoatBotFace on the track so far (shown, lockedUntil, wakeAt). Times are ms since 1970. blocking null means the request does not say, which blocks.";
  return "{\n " + JSON.stringify("about") + ": " + JSON.stringify(about) + ',\n "cases": [\n' + rows.join(",\n") + "\n ]\n}\n";
}
