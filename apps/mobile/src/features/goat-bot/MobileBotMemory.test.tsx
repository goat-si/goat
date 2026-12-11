import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import {
  ChannelGatewayError,
  EnvironmentAuthorizationError,
  EnvironmentId,
  goatBotChangeNoteMessage,
  goatBotForgetNoteMessage,
} from "@goat2/contracts";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityState,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityState?: { expanded?: boolean };
  }) => (
    <button onClick={onPress} disabled={disabled} aria-expanded={accessibilityState?.expanded}>
      {children}
    </button>
  ),
  TextInput: ({
    value,
    onChangeText,
    accessibilityLabel,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    accessibilityLabel?: string;
  }) => (
    <textarea
      aria-label={accessibilityLabel}
      value={value}
      onChange={(event) => onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
const state = vi.hoisted(() => ({
  data: null as unknown,
  cause: null as unknown,
  refresh: vi.fn(),
  requested: vi.fn(),
  copy: vi.fn(async (_text: string) => true),
}));
vi.mock("react-native-svg", () => ({
  default: (props: { testID?: string; width?: number; height?: number; viewBox?: string; children?: ReactNode }) => (
    <svg data-testid={props.testID} width={props.width} height={props.height} viewBox={props.viewBox}>
      {props.children}
    </svg>
  ),
  Path: (props: { d?: string }) => <path d={props.d} />,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: state.copy }));
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    listBotNotes: (target: unknown) => {
      state.requested(target);
      return "notes";
    },
  },
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: unknown) => ({
    data: atom === null ? null : state.data,
    cause: atom === null ? null : state.cause,
    error: state.cause === null ? null : "failed",
    isPending: false,
    isSuccess: state.data !== null,
    refresh: state.refresh,
  }),
}));
import { MobileBotMemory } from "./MobileBotMemory";
import type { MobileNoteWordings } from "./mobileNoteWordings";

const environmentId = EnvironmentId.make("env");
const older = { index: 0, date: null, text: "Keep replies short" };
const newer = { index: 1, date: "2026-11-07", text: 'Reply in "Korean"' };
const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | undefined;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  container.remove();
});

type Props = Partial<Parameters<typeof MobileBotMemory>[0]>;
function setup(options: { data?: unknown; cause?: unknown } = {}) {
  state.data =
    options.data === undefined
      ? { revision: "r", notes: [newer, older], truncated: false }
      : options.data;
  state.cause = options.cause ?? null;
  state.refresh.mockReset();
  state.requested.mockReset();
}
// The home keeps the wordings being written; this holds them the same way.
function Memory(props: Props) {
  const [wordings, setWordings] = useState<MobileNoteWordings>(new Map());
  return (
    <MobileBotMemory
      environmentId={environmentId}
      connected
      supported
      member={false}
      wordings={wordings}
      onWordingChange={(note, wording) =>
        setWordings((current) => {
          const next = new Map(current);
          if (wording === null) next.delete(note);
          else next.set(note, wording);
          return next;
        })
      }
      {...props}
    />
  );
}
async function render(props: Props = {}) {
  document.body.appendChild(container);
  if (!root) root = createRoot(container);
  await act(async () => root?.render(<Memory {...props} />));
}
const button = (label: string) =>
  [...container.querySelectorAll("button")].find((item) => item.textContent === label);
async function press(label: string) {
  const target = button(label);
  expect(target).toBeDefined();
  await act(async () => target?.click());
}

it("lists notes newest first with their date and says how GOAT Bot uses them", async () => {
  setup();
  await render();
  expect(container.textContent).toContain(
    "GOAT Bot uses notes from its next conversation session. Notes are shared with Slack and iMessage.",
  );
  const text = container.textContent ?? "";
  expect(text.indexOf('2026-11-07Reply in "Korean"')).toBeLessThan(
    text.indexOf("UndatedKeep replies short"),
  );
  expect(text).not.toContain("Every bot on this computer shares these notes with GOAT Bot.");
});

it("says when there are no notes yet, and a member's tab says they are shared", async () => {
  setup({ data: { revision: null, notes: [], truncated: false } });
  await render({ member: true });
  expect(container.textContent).toContain("No notes yet");
  expect(container.textContent).toContain("Ask GOAT Bot to remember a standing rule.");
  expect(container.textContent).toContain(
    "Every bot on this computer shares these notes with GOAT Bot.",
  );
});

it("Ask to forget drafts the quoted note and nothing else", async () => {
  setup();
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  await press("Ask to forget");
  expect(onDraft).toHaveBeenCalledTimes(1);
  expect(onDraft).toHaveBeenCalledWith(goatBotForgetNoteMessage(newer.text));
});

it("Ask to change asks for the new wording first, then drafts the quoted change", async () => {
  setup();
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  await press("Ask to change");
  const field = container.querySelector<HTMLTextAreaElement>('[aria-label="New wording"]')!;
  expect(field.value).toBe(newer.text);
  expect(button("Fill message")?.disabled).toBe(true);
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(field, "Reply in English");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await press("Fill message");
  expect(onDraft).toHaveBeenCalledWith(goatBotChangeNoteMessage(newer.text, "Reply in English"));
});

it("cannot ask while the chat cannot send", async () => {
  setup();
  await render();
  expect(button("Ask to forget")?.disabled).toBe(true);
  expect(button("Ask to change")?.disabled).toBe(true);
});

it("offline says so and loads once GOAT Bot is back", async () => {
  setup();
  await render({ connected: false });
  expect(container.textContent).toContain("Notes are unavailable while GOAT Bot is offline.");
  expect(state.requested).not.toHaveBeenCalled();
  await render({ connected: true });
  expect(state.requested).toHaveBeenCalled();
  expect(container.textContent).toContain('Reply in "Korean"');
});

it("an older server is not asked for notes", async () => {
  setup();
  await render({ supported: false });
  expect(container.textContent).toContain("Notes need a newer GOAT server.");
  expect(state.requested).not.toHaveBeenCalled();
});

it.each([
  {
    name: "missing memory read",
    cause: new EnvironmentAuthorizationError({ message: "no", requiredScope: "memory:read" }),
    copy: "This device can't read GOAT Bot's notes.",
    retry: false,
  },
  {
    name: "not GOAT Bot's home",
    cause: new ChannelGatewayError({ reason: "not_home" }),
    copy: "GOAT Bot's notes are on its home computer.",
    retry: false,
  },
  {
    name: "other failure",
    cause: new Error("socket"),
    copy: "Couldn't load GOAT Bot's notes.",
    retry: true,
  },
])("shows why notes cannot load: $name", async ({ cause, copy, retry }) => {
  setup({ data: null, cause });
  await render();
  expect(container.textContent).toContain(copy);
  expect(button("Try again") !== undefined).toBe(retry);
  if (!retry) return;
  state.refresh.mockClear();
  await press("Try again");
  expect(state.refresh).toHaveBeenCalledTimes(1);
});

it("asks again when opened and whenever the bot answers or a task moves on", async () => {
  setup();
  await render({ refreshKey: "a" });
  expect(state.refresh).toHaveBeenCalledTimes(1);
  await render({ refreshKey: "a" });
  expect(state.refresh).toHaveBeenCalledTimes(1);
  await render({ refreshKey: "b" });
  expect(state.refresh).toHaveBeenCalledTimes(2);
});
it("a new list drops an open change so new wording never lands on another note", async () => {
  setup();
  await render({ onDraft: () => true });
  // The older note is index 0; once it is forgotten the newer note becomes index 0.
  const changes = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent === "Ask to change",
  );
  await act(async () => changes[1]?.click());
  expect(container.querySelector<HTMLTextAreaElement>('[aria-label="New wording"]')?.value).toBe(
    older.text,
  );
  state.data = { revision: "r2", notes: [{ ...newer, index: 0 }], truncated: false };
  await render({ onDraft: () => true });
  expect(container.textContent).toContain(newer.text);
  expect(container.querySelector('[aria-label="New wording"]')).toBeNull();
});
async function typeWording(text: string) {
  const field = container.querySelector<HTMLTextAreaElement>('[aria-label="New wording"]')!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(field, text);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

it("keeps a note's new wording when the bot writes another note meanwhile", async () => {
  setup();
  await render({ onDraft: () => true });
  const changes = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent === "Ask to change",
  );
  await act(async () => changes[1]?.click());
  await typeWording("Keep replies very short");
  // The bot adds a note: the file's revision changes and every line moves down one place.
  state.data = {
    revision: "r2",
    notes: [{ index: 2, date: "2026-11-11", text: "Use metric units" }, { ...newer }, { ...older }],
    truncated: false,
  };
  await render({ onDraft: () => true });
  expect(container.querySelector<HTMLTextAreaElement>('[aria-label="New wording"]')?.value).toBe(
    "Keep replies very short",
  );
});

it("shows a new wording on its own, to copy or discard, once its note is gone", async () => {
  setup();
  await render({ onDraft: () => true });
  const changes = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent === "Ask to change",
  );
  await act(async () => changes[1]?.click());
  await typeWording("Keep replies very short");
  state.data = { revision: "r2", notes: [{ ...newer, index: 0 }], truncated: false };
  await render({ onDraft: () => true });
  // It never lands on another note.
  expect(container.querySelector('[aria-label="New wording"]')).toBeNull();
  expect(container.textContent).toContain("“Keep replies short” changed while you wrote");
  expect(container.textContent).toContain("Keep replies very short");
  state.copy.mockClear();
  await press("Copy");
  expect(state.copy).toHaveBeenCalledWith("Keep replies very short", { target: "new wording" });
  await press("Discard");
  expect(container.textContent).not.toContain("Keep replies very short");
});

it("a note whose text names an object property still lists and can be changed", async () => {
  setup({
    data: {
      revision: "r",
      notes: [{ index: 0, date: null, text: "constructor" }],
      truncated: false,
    },
  });
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  expect(container.textContent).toContain("constructor");
  expect(button("Ask to change")).toBeDefined();
  await press("Ask to change");
  await typeWording("toString");
  await press("Fill message");
  expect(onDraft).toHaveBeenCalledWith(goatBotChangeNoteMessage("constructor", "toString"));
});

const editorAfter = (date: string) => {
  const text = container.textContent ?? "";
  const field = container.querySelector<HTMLTextAreaElement>('[aria-label="New wording"]');
  return { field, after: field !== null && text.indexOf(date) < text.lastIndexOf("Discard") };
};

it("opens the change on the note pressed when two notes read the same but differ by date", async () => {
  setup({
    data: {
      revision: "r1",
      notes: [
        { index: 1, date: "2026-11-10", text: "Keep replies short" },
        { index: 0, date: "2026-11-01", text: "Keep replies short" },
      ],
      truncated: false,
    },
  });
  await render({ onDraft: () => true });
  const changes = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent === "Ask to change",
  );
  await act(async () => changes[1]?.click());
  // Only the older note opens its editor; the newer one still offers Ask to change.
  expect(container.querySelectorAll('[aria-label="New wording"]')).toHaveLength(1);
  const text = container.textContent ?? "";
  expect(text.indexOf("2026-11-01")).toBeLessThan(text.indexOf("Discard"));
  expect(text.indexOf("Ask to change")).toBeLessThan(text.indexOf("2026-11-01"));
  // A new read with both notes still there keeps the wording on the older one.
  await typeWording("Keep replies very short");
  state.data = {
    revision: "r2",
    notes: (state.data as { notes: unknown[] }).notes,
    truncated: false,
  };
  await render({ onDraft: () => true });
  expect(editorAfter("2026-11-01")).toMatchObject({ after: true });
  expect(editorAfter("2026-11-01").field?.value).toBe("Keep replies very short");
});

it("offers no fill for a note whose text another note shares, since the request could change the other one", async () => {
  setup({
    data: {
      revision: "r1",
      notes: [
        { index: 2, date: "2026-11-11", text: "Use metric units" },
        { index: 1, date: "2026-11-10", text: "Keep replies short" },
        { index: 0, date: "2026-11-01", text: "Keep replies short" },
      ],
      truncated: false,
    },
  });
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  const changes = () =>
    [...container.querySelectorAll("button")].filter(
      (item) => item.textContent === "Ask to change",
    );
  await act(async () => changes()[2]?.click());
  await typeWording("Keep replies very short");
  expect(button("Fill message")).toBeUndefined();
  expect(container.textContent).toContain(
    "More than one note reads “Keep replies short”, so GOAT Bot can't tell which one you mean.",
  );
  state.copy.mockClear();
  await press("Copy");
  expect(state.copy).toHaveBeenCalledWith("Keep replies very short", { target: "new wording" });
  expect(onDraft).not.toHaveBeenCalled();
  // The wording survives another read of the file.
  state.data = { ...(state.data as object), revision: "r2" };
  await render({ onDraft });
  expect(container.querySelector<HTMLTextAreaElement>('[aria-label="New wording"]')?.value).toBe(
    "Keep replies very short",
  );
  // A note with text of its own still fills as before.
  await act(async () => changes()[0]?.click());
  const fields = container.querySelectorAll<HTMLTextAreaElement>('[aria-label="New wording"]');
  const unique = fields[0]!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(unique, "Use metric units only");
    unique.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await press("Fill message");
  expect(onDraft).toHaveBeenCalledWith(
    goatBotChangeNoteMessage("Use metric units", "Use metric units only"),
  );
  await press("Discard");
  expect(container.querySelector('[aria-label="New wording"]')).toBeNull();
});

it("holds back forget and change for notes whose words differ only in spacing", async () => {
  setup({
    data: {
      revision: "r1",
      notes: [
        { index: 1, date: "2026-11-10", text: "Use  pnpm" },
        { index: 0, date: "2026-11-01", text: "Use pnpm" },
      ],
      truncated: false,
    },
  });
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  const forgets = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent === "Ask to forget",
  );
  await act(async () => forgets[1]?.click());
  expect(onDraft).not.toHaveBeenCalled();
  expect(container.textContent).toContain(
    "More than one note reads “Use pnpm”, so GOAT Bot can't tell which one you mean.",
  );
  await press("Discard");
  await act(async () => forgets[0]?.click());
  expect(onDraft).not.toHaveBeenCalled();
});

it("holds back forget and change on a list cut to the newest part of memory.md, since a note out of view may read the same", async () => {
  setup({ data: { revision: "r1", notes: [sourced(0, "Reply in Korean")], truncated: true } });
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  await press("Ask to forget");
  expect(onDraft).not.toHaveBeenCalled();
  expect(container.textContent).toContain(
    "This list shows only the newest part of memory.md, so another note may also read “Reply in Korean” and GOAT Bot can't tell which one you mean.",
  );
  await press("Discard");
  await press("Ask to change");
  await typeWording("Reply in English");
  expect(button("Fill message")).toBeUndefined();
  await press("Copy");
  expect(state.copy).toHaveBeenCalledWith("Reply in English", { target: "new wording" });
  expect(onDraft).not.toHaveBeenCalled();
});

it("keeps a wording apart when a new read leaves identical notes it cannot tell apart", async () => {
  const same = { date: "2026-11-10", text: "Keep replies short" };
  setup({
    data: {
      revision: "r1",
      notes: [
        { index: 1, ...same },
        { index: 0, ...same },
      ],
      truncated: false,
    },
  });
  await render({ onDraft: () => true });
  const changes = [...container.querySelectorAll("button")].filter(
    (item) => item.textContent === "Ask to change",
  );
  await act(async () => changes[1]?.click());
  expect(container.querySelectorAll('[aria-label="New wording"]')).toHaveLength(1);
  await typeWording("Keep replies very short");
  state.data = {
    revision: "r2",
    notes: [
      { index: 2, ...same },
      { index: 1, ...same },
      { index: 0, date: null, text: "Other" },
    ],
    truncated: false,
  };
  await render({ onDraft: () => true });
  expect(container.querySelector('[aria-label="New wording"]')).toBeNull();
  expect(container.textContent).toContain("Keep replies very short");
  expect(button("Copy")).toBeDefined();
  expect(button("Discard")).toBeDefined();
});
const sourced = (index: number, text: string, extra: Record<string, unknown> = {}) => ({
  index,
  date: "2026-11-07",
  text,
  ...extra,
});
const PARTIAL =
  "memory.md is larger than 64 KB, so this list shows only complete notes from its newest 64 KB. The rest of the file is unchanged.";

it("says where each note was asked for", async () => {
  setup({
    data: {
      revision: "r1",
      notes: [
        sourced(2, "Reply in Korean", {
          source: {
            kind: "shown",
            inputId: "i",
            channel: "slack",
            botId: "main",
            from: "Juni",
            at: "2026-11-07T10:00:00.000Z",
          },
        }),
        sourced(1, "Keep it short", { source: { kind: "elsewhere" } }),
        { index: 0, date: null, text: "Written by hand" },
      ],
      truncated: false,
    },
  });
  await render();
  const text = container.textContent ?? "";
  expect(text).toMatch(/Slack, Juni, Nov [78]/);
  expect(text).toContain("Asked in another conversation");
  expect(text.match(/Asked in another conversation/g)).toHaveLength(1);
});

it("keeps replaced notes behind a toggle that says whether it is open", async () => {
  setup({
    data: {
      revision: "r1",
      notes: [
        sourced(1, "Reply in English", { replaces: "Reply in Korean" }),
        sourced(0, "Reply in Korean", { replacedBy: 1 }),
      ],
      truncated: false,
    },
  });
  await render({ onDraft: () => true });
  expect(container.textContent).toContain("Replaces: “Reply in Korean”");
  expect(container.textContent).not.toContain("Replaced by:");
  expect(button("Show replaced notes (1)")?.getAttribute("aria-expanded")).toBe("false");
  await press("Show replaced notes (1)");
  expect(container.textContent).toContain("Replaced by: “Reply in English”");
  expect(button("Hide replaced notes")?.getAttribute("aria-expanded")).toBe("true");
  expect(
    [...container.querySelectorAll("button")].filter(
      (item) => item.textContent === "Ask to forget",
    ),
  ).toHaveLength(1);
  await press("Hide replaced notes");
  expect(container.textContent).not.toContain("Replaced by:");
});

it("a correction that arrives while a change is open drops the change and hides the old note", async () => {
  setup({ data: { revision: "r1", notes: [sourced(0, "Reply in Korean")], truncated: false } });
  await render({ onDraft: () => true, refreshKey: "a" });
  await press("Ask to change");
  expect(container.querySelector('[aria-label="New wording"]')).not.toBeNull();
  state.data = {
    revision: "r2",
    notes: [
      sourced(1, "Reply in English", { replaces: "Reply in Korean" }),
      sourced(0, "Reply in Korean", { replacedBy: 1 }),
    ],
    truncated: false,
  };
  await render({ onDraft: () => true, refreshKey: "b" });
  expect(container.querySelector('[aria-label="New wording"]')).toBeNull();
  expect(
    [...container.querySelectorAll("button")].filter(
      (item) => item.textContent === "Ask to forget",
    ),
  ).toHaveLength(1);
});

it.each([
  { name: "with notes", notes: [sourced(0, "Reply in Korean")], body: "Reply in Korean" },
  {
    name: "with no complete note",
    notes: [],
    body: "No complete note fits in the newest 64 KB of memory.md.",
  },
])("explains a partial list $name", async ({ notes, body }) => {
  setup({ data: { revision: "r1", notes, truncated: true } });
  await render();
  expect(container.textContent).toContain(PARTIAL);
  expect(container.textContent).toContain(body);
  expect(container.textContent).not.toContain("No notes yet");
});

it("says when every note has been replaced", async () => {
  setup({
    data: { revision: "r1", notes: [sourced(0, "Old rule", { replacedBy: 5 })], truncated: false },
  });
  await render();
  expect(container.textContent).toContain("No current notes.");
  await press("Show replaced notes (1)");
  expect(container.textContent).toContain("Replaced by a later note");
});

it("offers no forget request for a note whose text another note shares, and still forgets one of its own", async () => {
  setup({
    data: {
      revision: "r1",
      notes: [
        { index: 2, date: "2026-11-11", text: "Use metric units" },
        { index: 1, date: "2026-11-10", text: "Keep replies short" },
        { index: 0, date: "2026-11-01", text: "Keep replies short" },
      ],
      truncated: false,
    },
  });
  const onDraft = vi.fn(() => true);
  await render({ onDraft });
  const forgets = () =>
    [...container.querySelectorAll("button")].filter(
      (item) => item.textContent === "Ask to forget",
    );
  // The older of the two "Keep replies short" notes.
  await act(async () => forgets()[2]?.click());
  expect(onDraft).not.toHaveBeenCalled();
  expect(container.textContent).toContain(
    "More than one note reads “Keep replies short”, so GOAT Bot can't tell which one you mean.",
  );
  state.copy.mockClear();
  await press("Copy");
  expect(state.copy).toHaveBeenCalledWith("Keep replies short", { target: "note" });
  await press("Discard");
  expect(container.textContent).not.toContain("so GOAT Bot can't tell which one you mean");
  expect(onDraft).not.toHaveBeenCalled();
  // A note with text of its own still drafts its forget request.
  await act(async () => forgets()[0]?.click());
  expect(onDraft).toHaveBeenCalledWith(goatBotForgetNoteMessage("Use metric units"));
  expect(container.querySelector('[data-testid="bot-memory-icon"]')).not.toBeNull();
});
