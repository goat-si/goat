import type { ComponentProps, ReactNode } from "react";
import { act, useImperativeHandle, useState, useSyncExternalStore, type Ref } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AsyncResult } from "effect/reactivity";
import * as Cause from "effect/Cause";
import { NoteConflictError } from "@goat2/contracts";
import type { NoteOutboxRow } from "@goat2/client-runtime/notes";
import { document as noteDocument, row } from "./test-fixtures";

vi.mock("react-native-reanimated", () => ({
  default: { View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div> },
  useReducedMotion: () => true,
  useSharedValue: (initial: number) => ({ value: initial }),
  useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
  cancelAnimation: () => {},
}));

const { mocks, Children } = vi.hoisted(() => ({
  Children: ({ children }: { children?: ReactNode }) => children,
  mocks: {
    revision: 0,
    listeners: new Set<() => void>(),
    rows: [] as ReadonlyArray<NoteOutboxRow>,
    connected: false,
    taskIndex: 0,
    taskText: "task",
    read: vi.fn(),
    remove: vi.fn(),
    alert: vi.fn(),
    goBack: vi.fn(),
    enqueue: vi.fn(),
    restore: vi.fn(),
    flush: vi.fn(),
    // Most cases pin the markdown source path; live cases drive the live editor stand-in.
    live: false,
    liveNext: "",
    liveCheckbox: false,
    preventRemove: false,
    sync: vi.fn(),
    feedNotes: [] as ReadonlyArray<{ path: string }>,
  },
}));
vi.mock("react-native", () => ({
  View: Children,
  ScrollView: Children,
  Alert: { alert: mocks.alert },
  Platform: { OS: "ios" },
}));
vi.mock("./live-editor/note-editor-support", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./live-editor/note-editor-support")>();
  return {
    ...actual,
    noteEditorSupport: (body: string) =>
      mocks.live ? actual.noteEditorSupport(body) : { kind: "source", reason: "" },
  };
});
vi.mock("./live-editor/NoteEditorToolbar", () => ({
  NoteEditorToolbar: (props: {
    save: { label: string; disabled: boolean; onPress: () => void } | null;
  }) =>
    props.save ? (
      <button disabled={props.save.disabled} onClick={props.save.onPress}>
        {props.save.label}
      </button>
    ) : null,
}));
vi.mock("./live-editor/NoteLiveEditor", () => ({
  useNoteEditorTheme: () => ({}),
  NoteLiveEditor: (props: {
    ref?: Ref<{ command: () => void; sync: () => Promise<boolean> }>;
    value: string;
    lineBreak: string;
    config: { editable: boolean; readOnly: boolean };
    onChange: (value: string, checkbox: boolean) => void;
    onFocusChange: (focused: boolean) => void;
    onPendingChange: (pending: boolean) => void;
    onRecoveryLost: () => void;
    onUnavailable: (reason: string) => void;
  }) => {
    // The page answers a save's sync by reporting any text it still held, then confirming.
    useImperativeHandle(props.ref, () => ({
      command: () => {},
      sync: async () => {
        const answer = await mocks.sync();
        if (answer.text !== undefined) props.onChange(answer.text, false);
        return answer.synced;
      },
    }));
    return (
      <div
        data-testid="live-editor"
        data-readonly={String(props.config.readOnly)}
        data-linebreak={props.lineBreak}
      >
        <output>{props.value}</output>
        <button onClick={() => props.onFocusChange(true)}>Focus live editor</button>
        <button onClick={() => props.onFocusChange(false)}>Blur live editor</button>
        <button onClick={() => props.onChange(mocks.liveNext, mocks.liveCheckbox)}>
          Live edit
        </button>
        <button onClick={() => props.onPendingChange(true)}>Editor resyncing</button>
        <button onClick={() => props.onPendingChange(false)}>Editor resynced</button>
        <button onClick={() => props.onRecoveryLost()}>Editor crashed mid-resync</button>
        <button
          onClick={() => {
            // NoteLiveEditor warns before falling back when the page may hold unsent text.
            props.onRecoveryLost();
            props.onUnavailable("Editor failed");
          }}
        >
          Editor failed
        </button>
      </div>
    );
  },
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children?: ReactNode }) => (
    <section data-testid="note-scroll-content">{children}</section>
  ),
}));
vi.mock("react-native-keyboard-controller", () => ({ KeyboardAvoidingView: Children }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: mocks.goBack, dispatch: vi.fn(), navigate: vi.fn() }),
  usePreventRemove: (prevent: boolean) => {
    mocks.preventRemove = prevent;
  },
}));
vi.mock("../../components/ui/AppBar", () => ({ AppBar: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: Children,
  AppTextInput: (props: {
    value: string;
    onChangeText: (value: string) => void;
    editable: boolean;
  }) => (
    <textarea
      value={props.value}
      disabled={!props.editable}
      onChange={(event) => props.onChangeText(event.target.value)}
    />
  ),
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: { label: string }) =>
    command.label === "delete" ? mocks.remove : mocks.read,
}));
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: ({
    markdown,
    onTaskListItemPress,
  }: {
    markdown: string;
    onTaskListItemPress?: (event: { index: number; checked: boolean; text: string }) => void;
  }) => {
    const [checked, setChecked] = useState(false);
    return (
      <>
        <p>{markdown}</p>
        <button
          disabled={!onTaskListItemPress}
          onClick={() => {
            setChecked(!checked);
            onTaskListItemPress?.({
              index: mocks.taskIndex,
              checked: !checked,
              text: mocks.taskText,
            });
          }}
        >
          Native checkbox {checked ? "checked" : "unchecked"}
        </button>
      </>
    );
  },
}));
vi.mock("./useNoteFiles", () => ({
  useNoteImageSource: () => async () => null,
  useOpenNoteLink: () => () => {},
}));
vi.mock("../files/FileMarkdownPreview", () => ({ useMarkdownPreviewStyles: () => ({}) }));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; disabled?: boolean; onPress: () => void }) => (
    <button disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("./NoteLinkedThread", () => ({ NoteLinkedThread: () => null }));
vi.mock("./rpc/notes", () => ({
  notesRpc: { read: { label: "read" }, delete: { label: "delete" } },
}));
vi.mock("./notes-state", () => ({
  notesCommandOptions: {},
  notesError: String,
  useNotesFeed: () => AsyncResult.success({ notes: mocks.feedNotes }),
  useNotesOutbox: () => {
    useSyncExternalStore(
      (listener) => {
        mocks.listeners.add(listener);
        return () => mocks.listeners.delete(listener);
      },
      () => mocks.revision,
    );
    return mocks.rows;
  },
  useNoteDraftAccess: () => ({
    canEdit: true,
    canStart: mocks.connected,
    connected: mocks.connected,
  }),
  flushNotes: mocks.flush,
  notesOutbox: {
    restore: mocks.restore,
    getSnapshot: () => mocks.rows,
    enqueue: mocks.enqueue,
    error: () => undefined,
  },
}));

import { NoteRouteScreen } from "./NoteRouteScreen";

let root: Root;
let container: HTMLDivElement;
const props = {
  route: { params: { environmentId: "hub", path: "note.md" } },
} satisfies ComponentProps<typeof NoteRouteScreen>;
const render = () => {
  mocks.revision++;
  for (const listener of mocks.listeners) listener();
  root.render(<NoteRouteScreen {...props} />);
};
function button(label: string) {
  const found = Array.from(container.querySelectorAll("button")).find(
    (entry) => entry.textContent === label,
  );
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}
function type(body: string) {
  const input = container.querySelector("textarea");
  if (!input) throw new Error("Missing note editor");
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(input, body);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = window.document.createElement("div");
  root = createRoot(container);
  mocks.rows = [row()];
  mocks.connected = false;
  mocks.taskIndex = 0;
  mocks.taskText = "task";
  mocks.live = false;
  mocks.liveNext = "";
  mocks.liveCheckbox = false;
  mocks.feedNotes = [];
  mocks.sync.mockReset().mockResolvedValue({ synced: true });
  mocks.read.mockReset().mockResolvedValue(AsyncResult.success(noteDocument()));
  mocks.remove.mockReset().mockResolvedValue(AsyncResult.success({ path: "note.md" }));
  mocks.alert.mockReset();
  mocks.goBack.mockReset();
  mocks.enqueue
    .mockReset()
    .mockImplementation(async (edit: { baseRevision: string | null }) => edit.baseRevision);
  mocks.restore.mockReset().mockResolvedValue(undefined);
  mocks.flush.mockReset().mockResolvedValue(undefined);
});
afterEach(() => act(() => root.unmount()));

/** Presses the destructive choice of the last confirmation the screen showed. */
function confirmLastAlert() {
  const choices = mocks.alert.mock.calls.at(-1)?.[2] as
    | ReadonlyArray<{ style?: string; onPress?: () => void }>
    | undefined;
  const confirm = choices?.find((choice) => choice.style === "destructive");
  if (!confirm?.onPress) throw new Error("Missing destructive confirmation");
  return confirm.onPress;
}

describe("note delete", () => {
  const synced = async () => {
    mocks.rows = [];
    mocks.connected = true;
    await act(async () => render());
  };

  it("deletes the loaded revision only after confirmation, then leaves the note", async () => {
    await synced();
    act(() => button("Delete note").click());
    expect(mocks.remove).not.toHaveBeenCalled();
    await act(async () => confirmLastAlert()());
    expect(mocks.remove).toHaveBeenCalledWith({
      environmentId: "hub",
      input: { path: "note.md", baseRevision: "b".repeat(64) },
    });
    expect(mocks.goBack).toHaveBeenCalledOnce();
  });

  it("keeps the note on a conflict, shows the hub's version and asks again before retrying", async () => {
    await synced();
    const current = noteDocument("theirs", "c".repeat(64));
    mocks.remove.mockResolvedValueOnce(
      AsyncResult.failure(
        Cause.fail(new NoteConflictError({ path: current.path, current, message: "changed" })),
      ),
    );
    act(() => button("Delete note").click());
    await act(async () => confirmLastAlert()());
    expect(mocks.goBack).not.toHaveBeenCalled();
    expect(container.textContent).toContain("theirs");
    expect(container.textContent).toContain("This note changed on the hub");
    expect(mocks.alert).toHaveBeenCalledOnce();
    act(() => button("Delete note").click());
    expect(mocks.alert).toHaveBeenCalledTimes(2);
    await act(async () => confirmLastAlert()());
    expect(mocks.remove).toHaveBeenLastCalledWith({
      environmentId: "hub",
      input: { path: "note.md", baseRevision: "c".repeat(64) },
    });
  });

  it("keeps the conflict version when an older read finishes after it", async () => {
    await synced();
    const older = Promise.withResolvers<unknown>();
    mocks.read.mockReturnValueOnce(older.promise);
    await act(async () => button("Refresh / sync").click());
    const current = noteDocument("theirs", "c".repeat(64));
    mocks.remove.mockResolvedValueOnce(
      AsyncResult.failure(
        Cause.fail(new NoteConflictError({ path: current.path, current, message: "changed" })),
      ),
    );
    act(() => button("Delete note").click());
    await act(async () => confirmLastAlert()());
    await act(async () => older.resolve(AsyncResult.success(noteDocument("older"))));
    expect(container.textContent).toContain("theirs");
    expect(container.textContent).not.toContain("older");
    expect(container.textContent).toContain("This note changed on the hub");
  });

  it("is unavailable offline or while this phone holds a draft", async () => {
    await synced();
    expect(button("Delete note").disabled).toBe(false);
    await act(async () => {
      mocks.connected = false;
      render();
    });
    expect(button("Delete note").disabled).toBe(true);
    await act(async () => {
      mocks.rows = [row()];
      mocks.connected = true;
      render();
    });
    expect(button("Delete note").disabled).toBe(true);
  });

  it("refuses a confirmation that arrives after a draft was saved on this phone", async () => {
    await synced();
    act(() => button("Delete note").click());
    mocks.rows = [row()];
    await act(async () => confirmLastAlert()());
    expect(mocks.remove).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Sync or discard them before deleting");
  });

  it("sends one request while a delete is in flight and blocks edits meanwhile", async () => {
    await synced();
    const pending = Promise.withResolvers<unknown>();
    mocks.remove.mockReturnValueOnce(pending.promise);
    act(() => button("Delete note").click());
    const confirm = confirmLastAlert();
    await act(async () => {
      confirm();
      confirm();
    });
    expect(mocks.remove).toHaveBeenCalledOnce();
    expect(button("Deleting…").disabled).toBe(true);
    expect(button("Edit markdown").disabled).toBe(true);
    await act(async () =>
      pending.resolve(AsyncResult.failure(Cause.fail(new Error("connection lost")))),
    );
    expect(mocks.goBack).not.toHaveBeenCalled();
    expect(container.textContent).toContain("connection lost");
    expect(button("Delete note").disabled).toBe(false);
  });
});

describe("note editor snapshot", () => {
  it("keeps unsaved text and releases saving after storage fails so the edit can be retried", async () => {
    const save = Promise.withResolvers<void>();
    mocks.enqueue.mockReturnValueOnce(save.promise);
    await act(async () => render());
    act(() => button("Edit markdown").click());
    act(() => type("keep this edit"));
    act(() => button("Save on phone").click());
    expect(button("Saving…").disabled).toBe(true);
    expect(container.querySelector("textarea")?.disabled).toBe(true);

    await act(async () => save.reject(new Error("Phone storage unavailable")));
    expect(container.textContent).toContain("Phone storage unavailable");
    expect(container.textContent).toContain("Unsaved edits");
    expect(container.querySelector("textarea")?.value).toBe("keep this edit");
    expect(container.querySelector("textarea")?.disabled).toBe(false);
    expect(button("Save on phone").disabled).toBe(false);
    expect(mocks.flush).not.toHaveBeenCalled();

    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenCalledTimes(2);
    expect(mocks.enqueue.mock.calls[1]?.[0]).toMatchObject({ body: "keep this edit" });
    expect(mocks.flush).toHaveBeenCalledOnce();
    expect(container.querySelector("textarea")).toBeNull();
    expect(container.textContent).not.toContain("Phone storage unavailable");
  });

  it("updates the saved-on-phone status through send, conflict and acknowledgement", async () => {
    await act(async () => render());
    const scrollContent = container.querySelector('[data-testid="note-scroll-content"]');
    expect(scrollContent).not.toBeNull();
    expect(
      scrollContent?.textContent?.startsWith("Saved on this phone · syncs when connected"),
    ).toBe(true);
    await act(async () => {
      mocks.rows = [{ ...row(), inFlight: row() }];
      render();
    });
    expect(scrollContent?.textContent).toContain("Syncing…");
    expect(container.textContent).not.toContain("Saved on this phone · syncs when connected");
    await act(async () => {
      mocks.rows = [{ ...row(), state: "conflict", current: noteDocument("theirs") }];
      render();
    });
    expect(scrollContent?.textContent).toContain("Needs your choice");
    expect(button("Compare versions").disabled).toBe(false);
    await act(async () => {
      mocks.rows = [];
      mocks.connected = true;
      render();
    });
    expect(scrollContent?.textContent).toContain("Synced with hub");
    expect(container.textContent).not.toContain("Needs your choice");
  });

  it("keeps newer unsaved text visible and saveable after the pending version is acknowledged", async () => {
    await act(async () => render());
    act(() => button("Edit markdown").click());
    act(() => type("unsaved B"));
    expect(container.querySelector("textarea")?.value).toBe("unsaved B");
    expect(container.querySelector('[data-testid="note-scroll-content"]')?.textContent).toContain(
      "Unsaved edits",
    );
    await act(async () => {
      mocks.connected = true;
      mocks.rows = [];
      render();
    });
    expect(container.querySelector("textarea")?.value).toBe("unsaved B");
    expect(button("Save on phone").disabled).toBe(false);
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenCalledWith(expect.objectContaining({ body: "unsaved B" }));
  });

  it("keeps a clean pending snapshot available offline after acknowledgement", async () => {
    await act(async () => render());
    await act(async () => {
      mocks.rows = [];
      render();
    });
    expect(container.textContent).toContain("mine");
    act(() => button("Edit markdown").click());
    expect(container.querySelector("textarea")?.value).toBe("mine");
  });

  it("retains a draft restored after mount when acknowledgement is followed by a failed read", async () => {
    const restored = Promise.withResolvers<void>();
    mocks.rows = [];
    mocks.restore.mockReturnValue(restored.promise);
    await act(async () => render());
    await act(async () => {
      mocks.rows = [row()];
      restored.resolve();
      render();
    });
    mocks.read.mockResolvedValue(AsyncResult.failure(Cause.fail(new Error("connection lost"))));
    await act(async () => {
      mocks.rows = [];
      mocks.connected = true;
      render();
    });
    expect(mocks.read).toHaveBeenCalled();
    act(() => button("Edit markdown").click());
    expect(container.querySelector("textarea")?.value).toBe("mine");
  });

  it("adopts Use theirs when the editor has no active edits", async () => {
    mocks.rows = [{ ...row(), state: "conflict", current: noteDocument("theirs") }];
    await act(async () => render());
    await act(async () => {
      mocks.rows = [];
      render();
    });
    act(() => button("Edit markdown").click());
    expect(container.querySelector("textarea")?.value).toBe("theirs");
  });

  it("preserves dirty text when a conflict row is removed by Use theirs", async () => {
    await act(async () => render());
    act(() => button("Edit markdown").click());
    act(() => type("unsaved B"));
    await act(async () => {
      mocks.rows = [{ ...row(), state: "conflict", current: noteDocument("theirs") }];
      render();
    });
    await act(async () => {
      mocks.rows = [];
      render();
    });
    expect(container.querySelector("textarea")?.value).toBe("unsaved B");
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenCalledWith(expect.objectContaining({ body: "unsaved B" }));
  });
});

it.each([
  ["footnote suppression", "- a\n[^a]:\n    - [ ] foot\n\n- [ ] last", 0, "foot"],
  ["tabbed blockquote", ">\t- [ ] a\n>\t\n>\t    - [ ] b\n\n- [ ] c", 1, "c"],
  ["ordered task after code", "    a\n  2. [ ] b\n\n- [ ] c", 0, "b"],
] as const)(
  "keeps %s taps out of the outbox, resets native state and offers markdown editing",
  async (_name, body, index, text) => {
    mocks.rows = [{ ...row(), body }];
    mocks.taskIndex = index;
    mocks.taskText = text;
    await act(async () => render());
    await act(async () => button("Native checkbox unchecked").click());
    expect(mocks.enqueue).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Use Edit markdown for this checkbox.");
    expect(button("Native checkbox unchecked")).toBeDefined();
    act(() => button("Edit markdown").click());
    expect(container.querySelector("textarea")?.value).toBe(body);
  },
);

it("enqueues a checkbox only when its native text and source slot agree", async () => {
  mocks.rows = [{ ...row(), body: "- [ ] **task**\n- [ ] other" }];
  await act(async () => render());
  await act(async () => button("Native checkbox unchecked").click());
  expect(mocks.enqueue).toHaveBeenCalledWith(
    expect.objectContaining({ body: "- [x] **task**\n- [ ] other" }),
  );
});

it("sends CJK display repairs to native but enqueues only the original checkbox edit", async () => {
  const body = "앞 **확인(1)**까지\n\n- [ ] 한국어__(설명)__은";
  mocks.rows = [{ ...row(), body }];
  mocks.taskText = "한국어(설명)은";
  await act(async () => render());
  expect(container.textContent).toContain("한국어**\u2060(설명)\u2060**은");
  await act(async () => button("Native checkbox unchecked").click());
  expect(mocks.enqueue).toHaveBeenCalledWith(
    expect.objectContaining({ body: body.replace("[ ]", "[x]") }),
  );
});

describe("live note editor", () => {
  const live = async (body: string) => {
    mocks.live = true;
    mocks.rows = [{ ...row(), body }];
    await act(async () => render());
  };
  const editor = () => container.querySelector('[data-testid="live-editor"]');

  it("saves exactly the text the editor reports and keeps editing while it has focus", async () => {
    await live("# Plan\n\n- [ ] ship\n");
    expect(editor()?.textContent).toContain("# Plan");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "# Plan\n\n- [ ] ship\n- [ ] 한글\n";
    act(() => button("Live edit").click());
    expect(container.textContent).toContain("Unsaved edits");
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenCalledWith(
      expect.objectContaining({ body: "# Plan\n\n- [ ] ship\n- [ ] 한글\n" }),
    );
    expect(editor()).not.toBeNull();
    expect(container.textContent).not.toContain("Unsaved edits");
  });

  it("saves a checkbox tap at once when the note is not being edited", async () => {
    await live("- [ ] ship\n");
    mocks.liveNext = "- [x] ship\n";
    mocks.liveCheckbox = true;
    await act(async () => button("Live edit").click());
    expect(mocks.enqueue).toHaveBeenCalledWith(expect.objectContaining({ body: "- [x] ship\n" }));
    expect(container.textContent).not.toContain("Unsaved edits");
  });

  it("stops editing when the editor loses focus without changes", async () => {
    mocks.connected = true;
    await live("note\n");
    act(() => button("Focus live editor").click());
    await act(async () => {
      mocks.rows = [];
      render();
    });
    expect(mocks.read).not.toHaveBeenCalled();
    act(() => button("Blur live editor").click());
    await act(async () => render());
    expect(mocks.read).toHaveBeenCalled();
    expect(button("Delete note").disabled).toBe(false);
  });

  it("hands the outbox its last save so a continuing save can take the hub's revision", async () => {
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenLastCalledWith(
      expect.objectContaining({ body: "v1\n", baseRevision: "a".repeat(64) }),
    );
    mocks.enqueue.mockResolvedValueOnce("c".repeat(64));
    mocks.liveNext = "v2\n";
    act(() => button("Live edit").click());
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenLastCalledWith(
      expect.objectContaining({ body: "v2\n", baseRevision: "a".repeat(64) }),
      { body: "v1\n", status: "idea" },
    );
    // The base the outbox chose is the base of the next save.
    mocks.liveNext = "v3\n";
    act(() => button("Live edit").click());
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenLastCalledWith(
      expect.objectContaining({ body: "v3\n", baseRevision: "c".repeat(64) }),
      { body: "v2\n", status: "idea" },
    );
  });

  it("holds saving and leaving while the editor re-reads its own text", async () => {
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    act(() => button("Editor resyncing").click());
    expect(button("Save on phone").disabled).toBe(true);
    expect(mocks.preventRemove).toBe(true);
    act(() => button("Editor resynced").click());
    expect(button("Save on phone").disabled).toBe(false);
  });

  it("holds status, delete, start work and hub reads while an unfocused editor re-syncs", async () => {
    await live("- [ ] task\n");
    act(() => button("Editor resyncing").click());
    expect(button("idea").disabled).toBe(true);
    expect(button("Delete note").disabled).toBe(true);
    expect(button("Start work from this note").disabled).toBe(true);
    await act(async () => {
      mocks.connected = true;
      mocks.rows = [];
      render();
    });
    expect(mocks.read).not.toHaveBeenCalled();
    act(() => button("Editor resynced").click());
    await act(async () => render());
    expect(mocks.read).toHaveBeenCalled();
    expect(button("idea").disabled).toBe(false);
  });

  it("refuses a delete confirmed after the editor started a re-sync", async () => {
    mocks.rows = [];
    mocks.connected = true;
    mocks.live = true;
    mocks.read.mockResolvedValue(AsyncResult.success(noteDocument("- [ ] task\n")));
    await act(async () => render());
    act(() => button("Delete note").click());
    act(() => button("Editor resyncing").click());
    await act(async () => confirmLastAlert()());
    expect(mocks.remove).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Save or discard them before deleting");
  });

  it("holds Retry saving while the editor re-syncs", async () => {
    mocks.enqueue.mockRejectedValueOnce(new Error("Phone storage unavailable"));
    await live("- [ ] task\n");
    mocks.liveNext = "- [x] task\n";
    mocks.liveCheckbox = true;
    await act(async () => button("Live edit").click());
    expect(button("Retry saving on phone").disabled).toBe(false);
    act(() => button("Editor resyncing").click());
    expect(button("Retry saving on phone").disabled).toBe(true);
  });

  it.each([
    ["the editor process ends", "Editor crashed mid-resync"],
    ["the editor falls back to source", "Editor failed"],
  ])("warns and keeps the edits unsaved when %s during a re-sync", async (_case, trigger) => {
    await live("- [ ] task\n");
    act(() => button("Editor resyncing").click());
    act(() => button(trigger).click());
    expect(container.textContent).toContain("the last few edits may be missing");
    expect(container.textContent).toContain("Unsaved edits");
    expect(mocks.enqueue).not.toHaveBeenCalled();
    expect(mocks.preventRemove).toBe(true);
  });

  it("saves the text the editor confirms, including typing that had not arrived yet", async () => {
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    // The final keystroke's message never arrived; the save's sync brings it.
    mocks.sync.mockResolvedValueOnce({ synced: true, text: "v1 last\n" });
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue.mock.lastCall?.[0]).toMatchObject({ body: "v1 last\n" });
  });

  it("saves nothing when the editor does not confirm its text", async () => {
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    mocks.sync.mockResolvedValueOnce({ synced: false });
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).not.toHaveBeenCalled();
    expect(container.textContent).toContain("nothing was saved");
  });

  it("keeps the recovery warning when the editor dies while a save waits for its text", async () => {
    const answer = Promise.withResolvers<{ synced: boolean }>();
    mocks.sync.mockReturnValueOnce(answer.promise);
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    act(() => button("Save on phone").click());
    act(() => button("Editor crashed mid-resync").click());
    await act(async () => answer.resolve({ synced: false }));
    expect(container.textContent).toContain("the last few edits may be missing");
    expect(container.textContent).not.toContain("nothing was saved");
    expect(mocks.enqueue).not.toHaveBeenCalled();
  });

  it("keeps the recovery warning when a save started before it finishes later", async () => {
    const pending = Promise.withResolvers<string>();
    mocks.enqueue.mockReturnValueOnce(pending.promise);
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    await act(async () => button("Save on phone").click());
    act(() => button("Editor crashed mid-resync").click());
    await act(async () => pending.resolve("a".repeat(64)));
    expect(container.textContent).toContain("the last few edits may be missing");
    expect(container.textContent).toContain("Unsaved edits");
    expect(mocks.flush).not.toHaveBeenCalled();
    expect(mocks.preventRemove).toBe(true);
  });

  it("ends editing for a saved new note on blur, so the hub read resumes", async () => {
    mocks.live = true;
    mocks.rows = [];
    mocks.feedNotes = [{ path: "new.md" }];
    await act(async () =>
      root.render(
        <NoteRouteScreen
          route={{ params: { environmentId: "hub", path: "new.md", create: true } }}
        />,
      ),
    );
    act(() => button("Focus live editor").click());
    mocks.liveNext = "# New\n";
    act(() => button("Live edit").click());
    await act(async () => button("Save on phone").click());
    act(() => button("Blur live editor").click());
    mocks.read.mockResolvedValue(
      AsyncResult.success({ ...noteDocument("# New\n"), path: "new.md" }),
    );
    await act(async () => {
      mocks.connected = true;
      mocks.revision++;
      for (const listener of mocks.listeners) listener();
    });
    expect(mocks.read).toHaveBeenCalled();
    expect(button("Delete note").disabled).toBe(false);
  });

  it("keeps Save for an empty new note while the keyboard is hidden", async () => {
    mocks.live = true;
    mocks.rows = [];
    await act(async () =>
      root.render(
        <NoteRouteScreen
          route={{ params: { environmentId: "hub", path: "new.md", create: true } }}
        />,
      ),
    );
    expect(button("Save on phone").disabled).toBe(false);
  });

  it("keeps the editor mounted when the last Windows line break is deleted", async () => {
    await live("a\r\nb");
    expect(editor()?.getAttribute("data-linebreak")).toBe("\r\n");
    const mounted = editor();
    act(() => button("Focus live editor").click());
    mocks.liveNext = "ab";
    act(() => button("Live edit").click());
    expect(editor()).toBe(mounted);
    expect(editor()?.getAttribute("data-linebreak")).toBe("\r\n");
  });

  it("keeps edits that arrive while a save is being written as unsaved", async () => {
    const pending = Promise.withResolvers<void>();
    mocks.enqueue.mockReturnValueOnce(pending.promise);
    await live("v0\n");
    act(() => button("Focus live editor").click());
    mocks.liveNext = "v1\n";
    act(() => button("Live edit").click());
    await act(async () => button("Save on phone").click());
    mocks.liveNext = "v2\n";
    act(() => button("Live edit").click());
    await act(async () => pending.resolve());
    expect(container.textContent).toContain("Unsaved edits");
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue.mock.lastCall?.[0]).toMatchObject({ body: "v2\n" });
  });

  it("offers Save for a new empty note while the editor has focus", async () => {
    mocks.live = true;
    mocks.rows = [];
    await act(async () =>
      root.render(
        <NoteRouteScreen
          route={{ params: { environmentId: "hub", path: "new.md", create: true } }}
        />,
      ),
    );
    act(() => button("Focus live editor").click());
    await act(async () => button("Save on phone").click());
    expect(mocks.enqueue).toHaveBeenCalledWith(
      expect.objectContaining({ path: "new.md", body: "" }),
    );
  });

  it("opens a note it cannot write back byte for byte as markdown source and says why", async () => {
    await live("# Mixed\r\nline\nline\r\n");
    expect(editor()).toBeNull();
    expect(container.textContent).toContain("mixes Windows and Unix line breaks");
    act(() => button("Edit markdown").click());
    // jsdom normalizes textarea line breaks; the native TextInput receives the raw string.
    expect(container.querySelector("textarea")).not.toBeNull();
  });
});
