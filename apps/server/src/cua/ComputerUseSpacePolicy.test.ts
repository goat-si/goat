import { expect, it } from "@effect/vitest";
import {
  needsSpaceCheck,
  readSpaceWindow,
  spaceCheckTarget,
  switchDestination,
} from "./ComputerUseSpacePolicy.ts";

const target = { pid: 42, windowId: 7 };
const window = {
  pid: 42,
  window_id: 7,
  layer: 0,
  current_space_id: 3,
  space_ids: [6],
  process_instance: "app:42:12345",
  on_current_space: false,
  is_on_screen: true,
};
const read = (rows: unknown[]) =>
  readSpaceWindow({ result: { structuredContent: { windows: rows } as object } }, target);

it("uses native membership of the exact layer-zero window on its display", () => {
  expect(read([window])?.on_current_space).toBe(false);
  expect(read([{ ...window, is_on_screen: false, on_current_space: true }])?.on_current_space).toBe(
    true,
  );
  for (const rows of [
    [],
    [window, window],
    [{ ...window, pid: 99 }],
    [{ ...window, layer: 3 }],
    [{ ...window, on_current_space: null }],
  ])
    expect(read(rows)).toBeUndefined();
  expect(switchDestination(read([window]))).toEqual({
    processInstance: window.process_instance,
    currentSpace: 3,
    targetSpaces: [6],
  });
  for (const patch of [
    { process_instance: null },
    { space_ids: [] },
    { space_ids: [3] },
    { current_space_id: null },
  ])
    expect(switchDestination(read([{ ...window, ...patch }]))).toBeUndefined();
});
it("keeps observation and window-addressed background input working across Spaces", () => {
  for (const name of ["get_window_state", "list_windows", "click", "press_key"])
    expect(needsSpaceCheck({ name, args: { pid: 42, window_id: 7 } })).toBe(false);
  for (const name of [
    "bring_to_front",
    "launch_app",
    "invoke_menu",
    "run_actions",
    "browser_prepare",
    "run_script",
  ])
    expect(needsSpaceCheck({ name, args: {} })).toBe(true);
  expect(
    needsSpaceCheck({ name: "run_steps", args: { app_scope: { apps: ["com.apple.TextEdit"] } } }),
  ).toBe(false);
  expect(
    needsSpaceCheck({ name: "run_actions", args: { app_scope: { apps: ["com.apple.TextEdit"] } } }),
  ).toBe(false);
  expect(needsSpaceCheck({ name: "press_key", args: { dispatch: "FoReGrOuNd" } })).toBe(true);
  expect(
    spaceCheckTarget({ name: "type_text_chars", args: { ...window, dispatch: "foreground" } }),
  ).toEqual(target);
  for (const [name, args] of [
    ["bring_to_front", { pid: 42 }],
    ["run_script", { pid: 42, window_id: 7 }],
    ["launch_app", { pid: 42, window_id: 7 }],
    ["click", { pid: 42, window_id: 7, target: { kind: "window", pid: 99, window_id: 7 } }],
  ] as const)
    expect(spaceCheckTarget({ name, args })).toBeUndefined();
});
