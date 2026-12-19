import { describe, expect, it } from "@effect/vitest";
import {
  ChatAttachmentId,
  CommandId,
  ComposerContextId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type OrchestrationV2ThreadLaunchInput,
} from "@goat2/contracts";
import type { ClientFrame, MachineNewThreadOptions, Project } from "@goat2/contracts-rs";
import { Effect } from "effect";
import { launchGoat2Thread } from "./commandMethod.ts";
import { listGoat2VcsRefs } from "./gitMethods.ts";
import { readGoat2MachineNewThreadOptions } from "./fleetFeed.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

// Owner P0 2026-12-12: a phone paired to one home host starts a new thread on any machine of that host's Pen 2 fleet.
// These pin the frames the phone sends for it (get_machine_new_thread_options, start_thread and list_refs with machine).

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const run = <A, E>(
  fn: (wire: Wire) => Effect.Effect<A, E>,
  host: ReturnType<typeof makeHostDouble>,
) =>
  Effect.runPromise(
    Effect.scoped(Effect.gen(function* () { return yield* fn(yield* makeGoat2Wire(host.socket)); })),
  );
const runExit = <A, E>(
  fn: (wire: Wire) => Effect.Effect<A, E>,
  host: ReturnType<typeof makeHostDouble>,
) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        return yield* Effect.exit(fn(yield* makeGoat2Wire(host.socket)));
      }),
    ),
  );

const macStudio = { nodeId: "mac-studio", name: "mac-studio" };
const at = "2026-12-12T00:00:00Z";
const project = (id: string, root: string, extra: Partial<Project> = {}): Project => ({
  id,
  title: root.split("/").at(-1)!,
  workspaceRoot: root,
  defaultModelSelection: null,
  scripts: [],
  createdAt: at,
  updatedAt: at,
  deletedAt: null,
  ...extra,
});
const provider = {
  instanceId: "codex",
  driver: "codex",
  displayName: "Codex",
  enabled: true,
  probe: {
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: at,
    models: [],
  },
};

const sentOf = (host: ReturnType<typeof makeHostDouble>, type: string) =>
  host.sent.filter((frame: ClientFrame) => frame.type === type);

describe("new thread on a machine of the paired host's fleet", () => {
  it("reads that machine's projects and models through the paired host", async () => {
    const options: MachineNewThreadOptions = {
      projects: [
        project("p-goat", "/Users/jun/Developer/goat"),
        project("p-old", "/Users/jun/old", { archivedAt: at }),
        project("p-gone", "/Users/jun/gone", { deletedAt: at }),
      ],
      providers: [provider as unknown as MachineNewThreadOptions["providers"][number]],
      worktreeProjectIds: ["p-goat"],
      addProject: true,
    };
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "get_machine_new_thread_options"
          ? { type: "command_result", ok: true, value: { machineNewThreadOptions: options } }
          : { type: "command_result", ok: true },
    });
    const result = await run((wire) => readGoat2MachineNewThreadOptions(wire, { machine: macStudio }), host);
    expect(sentOf(host, "get_machine_new_thread_options")).toEqual([
      expect.objectContaining({ type: "get_machine_new_thread_options", machine: macStudio }),
    ]);
    expect(result.machine).toEqual(macStudio);
    expect(result.projects.map((entry) => entry.id)).toEqual(["p-goat"]);
    expect(result.providers.map((entry) => [entry.instanceId, entry.driver, entry.installed])).toEqual([
      ["codex", "codex", true],
    ]);
    expect(result.worktreeProjectIds).toEqual(["p-goat"]);
    expect(result.addProject).toBe(true);
  });

  it("keeps the paired host's reason when it cannot reach that machine", async () => {
    const host = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: {
          code: "unavailable",
          reason: "not_available",
          message: "mac-studio is not connected right now: it is offline, not running GOAT 2, or no longer in this Pen mesh",
          retryable: false,
        },
      }),
    });
    const exit = await runExit((wire) => readGoat2MachineNewThreadOptions(wire, { machine: macStudio }), host);
    expect(exit._tag).toBe("Failure");
    expect(JSON.stringify(exit)).toContain("mac-studio is not connected right now");
  });

  const launchInput = (overrides: Partial<OrchestrationV2ThreadLaunchInput> = {}): OrchestrationV2ThreadLaunchInput => ({
    commandId: CommandId.make("c-fleet-1"),
    creationSource: "mobile",
    threadId: ThreadId.make("goat2-remote:mac-studio:draft-thread-1"),
    projectId: ProjectId.make("p-goat"),
    title: "Fix the fleet picker",
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    workspaceStrategy: { type: "root" },
    initialMessage: { text: "Fix the fleet picker", attachments: [] },
    ...overrides,
  });

  it("starts the thread on that machine (start_thread with machine) and returns it in remote form", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "start_thread"
          ? { type: "command_result", ok: true, value: { threadId: "thr-on-studio" } }
          : frame.type === "get_machine_new_thread_options"
            ? {
                type: "command_result",
                ok: true,
                value: { machineNewThreadOptions: { projects: [], providers: [], worktreeProjectIds: [] } },
              }
            : { type: "command_result", ok: true },
    });
    const result = await run(
      (wire) =>
        readGoat2MachineNewThreadOptions(wire, { machine: { nodeId: "mac-studio", name: "Mac Studio" } }).pipe(
          Effect.andThen(launchGoat2Thread(wire, launchInput())),
        ),
      host,
    );
    const starts = sentOf(host, "start_thread");
    expect(starts).toEqual([
      expect.objectContaining({
        type: "start_thread",
        clientRequestId: "c-fleet-1",
        kind: "user",
        projectId: "p-goat",
        text: "Fix the fleet picker",
        workspaceStrategy: { type: "root" },
        runtimeMode: "full-access",
        machine: { nodeId: "mac-studio", name: "Mac Studio" },
      }),
    ]);
    // The phone's own draft id never reaches the host; the paired host relays only the start's fields.
    expect(starts[0]).not.toHaveProperty("threadId");
    expect(starts[0]).not.toHaveProperty("attachments");
    expect(starts[0]).not.toHaveProperty("contextRecords");
    expect(result.threadId).toBe("goat2-remote:mac-studio:thr-on-studio");
    expect(result.projection.thread.id).toBe("goat2-remote:mac-studio:thr-on-studio");
  });

  it("writes context records into the text, since the relayed start carries none", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "start_thread"
          ? { type: "command_result", ok: true, value: { threadId: "thr-ctx" } }
          : { type: "command_result", ok: true },
    });
    const contextId = ComposerContextId.make("ctx-pr-42");
    await run(
      (wire) =>
        launchGoat2Thread(
          wire,
          launchInput({
            initialMessage: {
              text: `Address [#42](goat-context://v1/review-comment/${contextId}) there`,
              attachments: [],
              context: {
                version: 1 as const,
                records: [
                  {
                    version: 1 as const,
                    kind: "review-comment" as const,
                    contextId,
                    label: "#42",
                    sectionId: "pull-request:42",
                    sectionTitle: "PR #42",
                    filePath: "PR #42",
                    startIndex: 0,
                    endIndex: 0,
                    rangeLabel: "Fix mobile composer",
                    text: "PR #42 body",
                    diff: "",
                  },
                ],
              },
            },
          }),
        ),
      host,
    );
    const start = sentOf(host, "start_thread")[0] as { text?: string; contextRecords?: unknown };
    expect(start.contextRecords).toBeUndefined();
    expect(start.text).toContain("Address");
    expect(start.text).toContain("PR #42 body");
  });

  it("forwards image and file attachments when starting a new thread on another machine", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "start_thread"
          ? { type: "command_result", ok: true, value: { threadId: "thr-with-att" } }
          : { type: "command_result", ok: true },
    });
    const result = await run(
      (wire) =>
        launchGoat2Thread(
          wire,
          launchInput({
            initialMessage: {
              text: "See the screenshot and log",
              attachments: [
                {
                  type: "image",
                  id: ChatAttachmentId.make("att-img"),
                  name: "shot.png",
                  mimeType: "image/png",
                  sizeBytes: 128,
                } as never,
                {
                  type: "file",
                  id: ChatAttachmentId.make("att-file"),
                  name: "log.txt",
                  mimeType: "text/plain",
                  sizeBytes: 64,
                } as never,
              ],
            },
          }),
        ),
      host,
    );
    expect(result.threadId).toBe("goat2-remote:mac-studio:thr-with-att");
    expect(sentOf(host, "start_thread")).toEqual([
      expect.objectContaining({
        type: "start_thread",
        text: "See the screenshot and log",
        machine: { nodeId: "mac-studio", name: "mac-studio" },
        attachments: [
          { type: "image", id: "att-img", name: "shot.png", mimeType: "image/png", sizeBytes: 128 },
          { type: "file", id: "att-file", name: "log.txt", mimeType: "text/plain", sizeBytes: 64 },
        ],
      }),
    ]);
  });

  it("supports attachments-only first turn when starting a new thread on another machine", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "start_thread"
          ? { type: "command_result", ok: true, value: { threadId: "thr-att-only" } }
          : { type: "command_result", ok: true },
    });
    const result = await run(
      (wire) =>
        launchGoat2Thread(
          wire,
          launchInput({
            initialMessage: {
              text: "",
              attachments: [
                {
                  type: "image",
                  id: ChatAttachmentId.make("att-only"),
                  name: "only.png",
                  mimeType: "image/png",
                  sizeBytes: 42,
                } as never,
              ],
            },
          }),
        ),
      host,
    );
    expect(result.threadId).toBe("goat2-remote:mac-studio:thr-att-only");
    expect(sentOf(host, "start_thread")).toEqual([
      expect.objectContaining({
        type: "start_thread",
        text: "",
        machine: { nodeId: "mac-studio", name: "mac-studio" },
        attachments: [
          { type: "image", id: "att-only", name: "only.png", mimeType: "image/png", sizeBytes: 42 },
        ],
      }),
    ]);
  });

  it("lists that machine's refs with list_refs and machine", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "list_refs"
          ? {
              type: "command_result",
              ok: true,
              value: {
                listRefs: {
                  refs: [{ name: "goat2", current: true, isDefault: true, worktreePath: null }],
                  isRepo: true,
                  hasPrimaryRemote: true,
                  nextCursor: null,
                  totalCount: 1,
                },
              },
            }
          : { type: "command_result", ok: true },
    });
    const refs = await run(
      (wire) => listGoat2VcsRefs(wire, { cwd: "/Users/jun/Developer/goat", limit: 100, machine: macStudio }),
      host,
    );
    expect(sentOf(host, "list_refs")).toEqual([
      expect.objectContaining({ type: "list_refs", cwd: "/Users/jun/Developer/goat", machine: macStudio }),
    ]);
    expect(refs.refs.map((ref) => ref.name)).toEqual(["goat2"]);
  });
});
