import "~/index.css";
import { page, userEvent } from "vite-plus/test/browser";
import { EnvironmentId, ProjectId } from "@goat/contracts";
import { Cause } from "effect";
import { expect, it, vi } from "vite-plus/test";
import { act, fakeTimers, render } from "../../../test/render";
import { randomUUID } from "../../lib/utils";
import RoomPanel from "./RoomPanel";

const { read, change } = vi.hoisted(() => ({ read: vi.fn(), change: vi.fn() }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: { label: string }) =>
    command.label === "Read Super room" ? read : change,
}));
vi.mock("@goat/client-runtime/state/runtime", async (importActual) => {
  const actual = await importActual<typeof import("@goat/client-runtime/state/runtime")>();
  const { Atom } = await import("effect/reactivity");
  return {
    ...actual,
    createEnvironmentRpcCommand: (_: unknown, definition: { label: string }) => ({
      label: definition.label,
      permissionAtom: () => Atom.make(true),
    }),
  };
});
vi.mock("../../state/server", async (importActual) => {
  const actual = await importActual<typeof import("../../state/server")>();
  const { Atom } = await import("effect/reactivity");
  return {
    ...actual,
    serverEnvironment: {
      ...actual.serverEnvironment,
      providersValueAtom: Atom.family(() => Atom.make([])),
      configValueAtom: Atom.family((id: string) =>
        Atom.make(
          id === "groups"
            ? {
                environment: {
                  platform: { os: "darwin" },
                  capabilities: { superRoomSessions: true },
                },
                settings: { providerInstances: {} },
              }
            : undefined,
        ),
      ),
    },
  };
});
vi.mock("../../hooks/useSettings", async (importActual) => ({
  ...(await importActual<typeof import("../../hooks/useSettings")>()),
  useClientSettings: () => "locale",
}));

it("clears a recovered read error and keeps an unsuccessful post visible across polls", async () => {
  read
    .mockReset()
    .mockResolvedValueOnce({ _tag: "Failure", cause: Cause.fail("offline") })
    .mockResolvedValue({
      _tag: "Success",
      value: {
        enabled: true,
        limit: 2,
        providers: [],
        members: [],
        deliveries: [],
        messages: [{ seq: 1, author: null, text: "First message" }],
      },
    });
  change.mockReset().mockResolvedValue({ _tag: "Failure", cause: Cause.fail("post failed") });
  using _clock = fakeTimers();
  await using screen = await render(
    <RoomPanel environmentId={EnvironmentId.make("env")} projectId={ProjectId.make("project")} />,
  );
  expect(screen.getByRole("alert").element().textContent).toContain("offline");
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(screen.getByText("First message").elements()).toHaveLength(1);
  expect(screen.getByRole("alert").elements()).toHaveLength(0);
  await screen.getByRole("textbox").fill("Try posting");
  await screen.getByRole("button", { name: "Post", exact: true }).click();
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(screen.getByRole("alert").element().textContent).toContain("post failed");
  expect((screen.getByRole("textbox").element() as HTMLTextAreaElement).value).toBe("Try posting");
});

it("removes and adds a member in the selected group", async () => {
  const roomId = "204a4510-3ed1-4162-acf5-be4135bf324c";
  const projectId = ProjectId.make("project");
  const environmentId = EnvironmentId.make("groups");
  const provider = {
    handle: "tester",
    label: "Tester",
    modelSelection: { instanceId: "tester", model: "sample" },
  };
  let active = true;
  read.mockReset().mockImplementation(async () => ({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      providers: [provider],
      members: active ? [{ ...provider, threadId: "member" }] : [],
      deliveries: [],
      messages: [],
    },
  }));
  change.mockReset().mockImplementation(async ({ input }) => {
    active = input.change.active;
    return { _tag: "Success" };
  });
  await using screen = await render(
    <RoomPanel environmentId={environmentId} projectId={projectId} roomId={roomId} />,
  );
  await screen.getByText("Group members (1)").click();
  await page.getByRole("button", { name: "Remove" }).click();
  await expect.element(screen.getByText("Group members (0)")).toBeVisible();
  expect(change).toHaveBeenCalledWith({
    environmentId,
    input: { projectId, roomId, change: { kind: "membership", handle: "tester", active: false } },
  });
  await page.getByRole("button", { name: "Add" }).click();
  await expect.element(screen.getByText("Group members (1)")).toBeVisible();
});

it("retains the chosen audience across sends and restores it separately for each conversation", async () => {
  const provider = {
    handle: "codex",
    label: "Codex",
    modelSelection: { instanceId: "codex", model: "sample" },
  };
  read.mockReset().mockResolvedValue({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      defaultHandle: "codex",
      providers: [provider],
      members: [{ ...provider, threadId: "c" }],
      messages: [],
      deliveries: [],
    },
  });
  change.mockReset().mockResolvedValue({ _tag: "Success" });
  const projectId = ProjectId.make(randomUUID());
  const room = (roomId?: string) => (
    <RoomPanel
      key={roomId ?? "legacy"}
      environmentId={EnvironmentId.make("groups")}
      projectId={projectId}
      roomId={roomId}
    />
  );
  await using screen = await render(room());
  const select = screen.getByRole("combobox", { name: "Reply mode" });
  await expect.element(select).toHaveValue("auto");
  expect((select.element() as HTMLSelectElement).selectedOptions[0]?.text).toBe(
    "Direct messages are answered by Codex",
  );
  await userEvent.selectOptions(select, "all");
  for (const text of ["First question", "Follow-up"]) {
    await screen.getByRole("textbox").fill(text);
    await screen.getByRole("button", { name: "Post", exact: true }).click();
    expect(change).toHaveBeenLastCalledWith(
      expect.objectContaining({
        input: expect.objectContaining({ change: expect.objectContaining({ mode: "all", text }) }),
      }),
    );
    await expect.element(select).toHaveValue("all");
  }
  const second = randomUUID();
  await screen.rerender(room(second));
  await expect.element(select).toHaveValue("auto");
  await userEvent.selectOptions(select, "note");
  await screen.rerender(room());
  await expect.element(select).toHaveValue("all");
  await screen.rerender(room(second));
  await expect.element(select).toHaveValue("note");
});

it("previews explicit recipients over broadcast, identifies offline members, and keeps notes silent", async () => {
  const providers = ["codex", "builder"].map((handle) => ({
    handle,
    label: handle,
    modelSelection: { instanceId: handle, model: "model" },
  }));
  read.mockReset().mockResolvedValue({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      defaultHandle: "codex",
      providers,
      members: [...providers, { handle: "offline" }].map((p) => ({ ...p, threadId: p.handle })),
      messages: [],
      deliveries: [],
    },
  });
  change.mockReset().mockResolvedValue({ _tag: "Success" });
  await using screen = await render(
    <RoomPanel
      environmentId={EnvironmentId.make("groups")}
      projectId={ProjectId.make(randomUUID())}
    />,
  );
  const mode = screen.getByRole("combobox", { name: "Reply mode" });
  const draft = screen.getByRole("textbox");
  const send = screen.getByRole("button", { name: "Post", exact: true });
  await userEvent.selectOptions(mode, "all");
  await draft.fill("Everyone?");
  await expect.element(screen.getByRole("status")).toHaveTextContent("Unavailable: offline");
  await expect.element(send).toBeDisabled();
  await draft.fill("@missing review");
  await expect.element(screen.getByRole("status")).toHaveTextContent("Unknown provider @missing");
  await expect.element(send).toBeDisabled();
  await draft.fill("@builder review this");
  expect((mode.element() as HTMLSelectElement).selectedOptions[0]?.text).toBe("Will wake @builder");
  await send.click();
  expect(change.mock.lastCall?.[0].input.change).toMatchObject({
    mode: "auto",
    text: "@builder review this",
  });
  await expect.element(mode).toHaveValue("all");
  await userEvent.selectOptions(mode, "note");
  await draft.fill("logs from @missing @offline @codex");
  await expect.element(send).toBeEnabled();
  await send.click();
  expect(change.mock.lastCall?.[0].input.change).toMatchObject({
    mode: "note",
    text: "logs from @missing @offline @codex",
  });
});

it("opens at the latest message, preserves history reading, and follows a successful post", async () => {
  let messages = Array.from({ length: 16 }, (_, i) => ({
    seq: i + 1,
    author: null as string | null,
    text: "Message " + (i + 1),
  }));
  const append = (text: string, author: string | null = null) => {
    messages = [...messages, { seq: messages.length + 1, author, text }];
  };
  read.mockReset().mockImplementation(async () => ({
    _tag: "Success",
    value: { enabled: true, limit: 2, providers: [], members: [], deliveries: [], messages },
  }));
  change.mockReset().mockImplementation(async ({ input }) => {
    append(input.change.text);
    return { _tag: "Success" };
  });
  using _clock = fakeTimers();
  await using screen = await render(
    <div data-scroll-test-room="">
      <style>
        {
          "[data-scroll-test-room] ol { flex: none; height: 140px; overflow-y: auto } [data-scroll-test-room] li { min-height: 48px }"
        }
      </style>
      <RoomPanel environmentId={EnvironmentId.make("env")} projectId={ProjectId.make("project")} />
    </div>,
  );
  const list = screen.getByRole("list", { name: "Room messages" }).element();
  const gap = () => list.scrollHeight - list.clientHeight - list.scrollTop;
  expect(list.scrollTop).toBeGreaterThan(0);
  expect(gap()).toBeLessThanOrEqual(1);
  append("Incoming while following");
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(gap()).toBeLessThanOrEqual(1);
  list.scrollTop = 0;
  list.dispatchEvent(new Event("scroll"));
  append("Incoming while reading", "builder");
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(list.scrollTop).toBe(0);
  await expect.element(screen.getByRole("button", { name: "New replies" })).toBeVisible();
  await screen.getByRole("textbox").fill("My new message");
  await screen.getByRole("button", { name: "Post", exact: true }).click();
  await expect.element(screen.getByText("My new message")).toBeVisible();
  expect(gap()).toBeLessThanOrEqual(1);
});

it("keeps delivery details and retries behind the per-message receipt", async () => {
  read.mockReset().mockResolvedValue({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      providers: [],
      members: [],
      messages: [
        { seq: 1, author: null, text: "Review the changes", postedAt: "2026-12-02T10:15:00Z" },
      ],
      deliveries: [
        { seq: 1, handle: "Codex", state: "done", tokens: 42 },
        { seq: 1, handle: "OpenCode", state: "failed", tokens: null, retryable: true },
      ],
    },
  });
  change.mockReset().mockResolvedValue({ _tag: "Success" });
  await using screen = await render(
    <RoomPanel
      environmentId={EnvironmentId.make("groups")}
      projectId={ProjectId.make("project")}
    />,
  );
  const receipt = screen.getByText("Delivered 1 · Failed 1");
  await expect.element(receipt).toBeVisible();
  await expect.element(page.getByText(/42 tokens/)).not.toBeInTheDocument();
  await receipt.click();
  await screen
    .getByRole("group", { name: "Codex · Delivered" })
    .getByRole("button", { name: "View execution details" })
    .click();
  await expect.element(page.getByRole("dialog").getByText(/42 tokens/)).toBeVisible();
  await page.getByRole("button", { name: "Close" }).click();
  await screen
    .getByRole("group", { name: "OpenCode · Failed" })
    .getByRole("button", { name: "View execution details" })
    .click();
  await page.getByRole("dialog").getByRole("button", { name: "Retry" }).click();
  expect(change).toHaveBeenCalledWith(
    expect.objectContaining({
      input: expect.objectContaining({ change: { kind: "retry", seq: 1, handle: "OpenCode" } }),
    }),
  );
});

it("renders Markdown in saved user and member messages", async () => {
  read.mockReset().mockResolvedValue({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      members: [],
      providers: [],
      deliveries: [],
      messages: [
        { seq: 1, author: null, text: "请比较 **两个方案**" },
        {
          seq: 2,
          author: "codex",
          text: "## 建议\n\n- **扶苏**：第一项\n- **胡亥**：第二项\n\n1. 核对\n2. 复查\n\n```txt\nexample\n```",
        },
      ],
    },
  });
  await using screen = await render(
    <RoomPanel
      environmentId={EnvironmentId.make("groups")}
      projectId={ProjectId.make("project")}
    />,
  );
  const messages = screen.getByRole("list", { name: "Room messages" });
  await expect.element(screen.getByRole("heading", { name: "建议" })).toBeVisible();
  expect([...messages.element().querySelectorAll("strong")].map((el) => el.textContent)).toEqual(
    expect.arrayContaining(["两个方案", "扶苏", "胡亥"]),
  );
  expect(messages.element().querySelectorAll("ul > li")).toHaveLength(2);
  expect(messages.element().querySelectorAll(".chat-markdown ol > li")).toHaveLength(2);
  expect(messages.element().querySelector("pre")?.textContent).toContain("example");
});

it("targets a quoted follow-up without changing the room preference and jumps back to its source", async () => {
  const providers = ["codex", "builder"].map((handle) => ({
    handle,
    label: handle,
    modelSelection: { instanceId: handle, model: "model" },
  }));
  const question = { seq: 2, author: null, text: "Where is the regression?" };
  const answer = {
    seq: 3,
    parentSeq: 2,
    question: { seq: 2, number: 1 },
    author: "builder",
    text: "See the parser.",
  };
  read.mockReset().mockImplementation(async ({ input }) => ({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      defaultHandle: "codex",
      providers,
      members: providers.map((p) => ({ ...p, threadId: p.handle })),
      messages: input.before ? [question] : [answer],
      answers: input.before ? [answer] : [],
      deliveries: [],
    },
  }));
  change.mockReset().mockResolvedValue({ _tag: "Success" });
  await using screen = await render(
    <RoomPanel
      environmentId={EnvironmentId.make("groups")}
      projectId={ProjectId.make(randomUUID())}
    />,
  );
  const mode = screen.getByRole("combobox", { name: "Reply mode" });
  await userEvent.selectOptions(mode, "note");
  await screen.getByRole("button", { name: "Follow up" }).click();
  await screen.getByRole("textbox").fill("Check @codex's suggestion");
  await screen.getByRole("button", { name: "Post", exact: true }).click();
  expect(change.mock.lastCall?.[0].input.change).toMatchObject({
    mode: "auto",
    reference: { handle: "builder", seqs: [3] },
    text: "Check @codex's suggestion",
  });
  await expect.element(mode).toHaveValue("note");
  await screen.getByRole("button", { name: "Reply to #1" }).click();
  await expect.element(screen.getByText(question.text)).toBeVisible();
  expect(document.activeElement?.getAttribute("data-room-seq")).toBe("2");
});

it("broadcasts to four members, follows up on one of two replies, and retries only the failed delivery", async () => {
  const handles = ["codex", "opencode", "minimax", "deepseek"];
  const providers = handles.map((handle) => ({
    handle,
    label: handle,
    modelSelection: { instanceId: handle, model: "model" },
  }));
  const projectId = ProjectId.make(randomUUID());
  const environmentId = EnvironmentId.make("groups");
  const roomId = randomUUID();
  const question = { seq: 1, author: null, text: "Compare the two parsers" };
  const answers = [
    { seq: 2, parentSeq: 1, author: "opencode", text: "Parser B handles empty inputs" },
    { seq: 3, parentSeq: 1, author: "codex", text: "Parser A builds faster" },
  ];
  const followUp = { seq: 4, author: null, text: "Show me the empty-input case" };
  let posted = false;
  let answered = false;
  let followed = false;
  let failed = false;
  let retried = false;
  read.mockReset().mockImplementation(async () => ({
    _tag: "Success",
    value: {
      enabled: true,
      limit: 2,
      defaultHandle: "codex",
      providers,
      members: providers.map((p) => ({ ...p, threadId: p.handle })),
      messages: [
        ...(posted ? [question] : []),
        ...(answered ? answers : []),
        ...(followed ? [followUp] : []),
      ],
      answers: answered ? answers : [],
      deliveries: posted
        ? handles.map((handle) => {
            const answer = answered && answers.find((m) => m.author === handle);
            const retryable = handle === "minimax" && failed && !retried;
            return {
              seq: 1,
              handle,
              retryable,
              preview: !answered && handle === "codex" ? "Already public" : undefined,
              resultSeq: answer ? answer.seq : null,
              state: answer
                ? "done"
                : retryable
                  ? "failed"
                  : retried && handle === "minimax"
                    ? "queued"
                    : "running",
              detail: retryable ? "Provider timed out" : null,
              tokens: null,
            };
          })
        : [],
    },
  }));
  change.mockReset().mockImplementation(async ({ input }) => {
    if (input.change.kind === "retry") retried = true;
    else if (input.change.reference) followed = true;
    else posted = true;
    return { _tag: "Success" };
  });
  using _clock = fakeTimers();
  await using screen = await render(<RoomPanel {...{ environmentId, projectId, roomId }} />);
  const mode = screen.getByRole("combobox", { name: "Reply mode" });
  const draft = screen.getByRole("textbox");
  const send = screen.getByRole("button", { name: "Post", exact: true });
  await userEvent.selectOptions(mode, "all");
  await draft.fill(question.text);
  await send.click();
  await expect.element(screen.getByText("Already public")).toBeVisible();
  answered = true;
  await act(() => vi.advanceTimersByTimeAsync(3000));
  await expect.element(screen.getByText("Already public")).not.toBeInTheDocument();
  const original = screen.getByRole("listitem").filter({ hasText: question.text });
  await expect.element(original.getByText(/2\/4 replied/)).toBeVisible();
  await screen
    .getByRole("listitem")
    .filter({ hasText: answers[0]!.text })
    .getByRole("button", { name: "Follow up" })
    .click();
  await draft.fill(followUp.text);
  await send.click();
  await expect.element(mode).toHaveValue("all");
  failed = true;
  await act(() => vi.advanceTimersByTimeAsync(3000));

  await original.getByText(/2\/4 replied/).click();
  await original
    .getByRole("group", { name: "minimax · Failed" })
    .getByRole("button", { name: "View execution details" })
    .click();
  const dialog = page.getByRole("dialog");
  const retry = dialog.getByRole("button", { name: "Retry" });
  await expect.element(dialog.getByText("Provider timed out")).toBeVisible();
  await retry.click();
  await expect.element(dialog.getByText("Provider timed out")).not.toBeInTheDocument();
  const target = (change: object) => ({ environmentId, input: { projectId, roomId, change } });
  expect(change.mock.calls.map(([command]) => command)).toEqual([
    target({ kind: "post", mode: "all", requestId: expect.any(String), text: question.text }),
    target({
      kind: "post",
      mode: "auto",
      requestId: expect.any(String),
      text: followUp.text,
      reference: { handle: "opencode", seqs: [2] },
    }),
    target({ kind: "retry", handle: "minimax", seq: 1 }),
  ]);
});
