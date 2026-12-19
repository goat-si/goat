// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import { encodeRemoteMachineThreadId } from "@goat2/client";
import type { ScopedThreadRef } from "@goat2/contracts";
import { currentPenActiveScope, resetPenActiveScopeForTests } from "../../connection/penActiveScope";
import { ThreadPenFocusScope } from "./ThreadPenFocusScope";

const nav = vi.hoisted(() => ({ focused: true }));
vi.mock("@react-navigation/native", () => ({ useIsFocused: () => nav.focused }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLElement;

function ref(environmentId: string, threadId: string): ScopedThreadRef {
  return { environmentId, threadId } as ScopedThreadRef;
}

beforeEach(() => {
  nav.focused = true;
  host = document.createElement("div");
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  resetPenActiveScopeForTests();
});

it("claims the focused thread and releases it on blur, thread change and unmount", () => {
  act(() => root.render(<ThreadPenFocusScope threadRef={ref("e1", "t1")} />));
  expect(currentPenActiveScope()).toEqual({ environmentId: "e1", threadId: "t1" });

  nav.focused = false;
  act(() => root.render(<ThreadPenFocusScope threadRef={ref("e1", "t1")} />));
  expect(currentPenActiveScope()).toBeNull();

  nav.focused = true;
  act(() => root.render(<ThreadPenFocusScope threadRef={ref("e1", "t2")} />));
  expect(currentPenActiveScope()).toEqual({ environmentId: "e1", threadId: "t2" });

  act(() => root.render(<ThreadPenFocusScope threadRef={null} />));
  expect(currentPenActiveScope()).toBeNull();

  act(() => root.render(<ThreadPenFocusScope threadRef={ref("e2", "t3")} />));
  expect(currentPenActiveScope()).toEqual({ environmentId: "e2", threadId: "t3" });
  act(() => root.unmount());
  expect(currentPenActiveScope()).toBeNull();
  root = createRoot(host);
});

it("names a thread reached through another machine by its id on that machine", () => {
  act(() => root.render(<ThreadPenFocusScope threadRef={ref("hub-env", encodeRemoteMachineThreadId("node/b", "t7"))} />));
  expect(currentPenActiveScope()).toEqual({ environmentId: "hub-env", threadId: "t7" });
});
