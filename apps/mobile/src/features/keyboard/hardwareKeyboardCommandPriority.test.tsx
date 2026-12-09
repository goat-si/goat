import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vite-plus/test";

import { dispatchHardwareKeyboardCommand, useHardwareKeyboardCommand } from "./hardwareKeyboardCommands";
import { useConversationFindShortcut } from "../conversation-find/useConversationFindShortcut";
import { closeConversationFind, readConversationFind } from "../conversation-find/conversationFindStore";

const calls: string[] = [];
function Registrant(props: { readonly name: string; readonly priority?: number; readonly pass?: boolean }) {
  useHardwareKeyboardCommand(
    "focusSearch",
    () => {
      calls.push(props.name);
      return props.pass ? false : true;
    },
    props.priority,
  );
  return null;
}

const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  calls.length = 0;
  closeConversationFind();
});

it("runs a higher priority handler first, whatever registered last", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root = createRoot(container);
  await act(async () =>
    root?.render(
      <>
        <Registrant name="find" priority={1} />
        <Registrant name="list" />
      </>,
    ),
  );
  expect(dispatchHardwareKeyboardCommand("focusSearch")).toBe(true);
  expect(calls).toEqual(["find"]);
});

it("falls through to the list search when the conversation passes", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root = createRoot(container);
  await act(async () =>
    root?.render(
      <>
        <Registrant name="list" />
        <Registrant name="find" priority={1} pass />
      </>,
    ),
  );
  expect(dispatchHardwareKeyboardCommand("focusSearch")).toBe(true);
  expect(calls).toEqual(["find", "list"]);
});

function Conversation(props: { readonly onScreen: boolean }) {
  useConversationFindShortcut("env:t1", props.onScreen);
  return null;
}

it("opens the find bar of the conversation on screen, and leaves Cmd+F to list search when it is covered", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root = createRoot(container);
  await act(async () =>
    root?.render(
      <>
        <Conversation onScreen={false} />
        <Registrant name="list" />
      </>,
    ),
  );
  dispatchHardwareKeyboardCommand("focusSearch");
  expect(calls).toEqual(["list"]);
  expect(readConversationFind().key).toBeNull();
  await act(async () =>
    root?.render(
      <>
        <Conversation onScreen />
        <Registrant name="list" />
      </>,
    ),
  );
  dispatchHardwareKeyboardCommand("focusSearch");
  expect(calls).toEqual(["list"]);
  expect(readConversationFind().key).toBe("env:t1");
});
