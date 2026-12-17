// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, MemorySpaceId } from "@goat2/contracts";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  alert: vi.fn(),
  upsert: vi.fn(),
  dispatch: vi.fn(),
  hardwareBack: null as null | (() => boolean),
  preventRemove: null as null | { enabled: boolean; callback: (e: { data: { action: unknown } }) => void },
}));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ dispatch: mocks.dispatch }),
  usePreventRemove: (enabled: boolean, callback: (e: { data: { action: unknown } }) => void) => {
    mocks.preventRemove = { enabled, callback };
  },
}));
vi.mock("expo-crypto", () => ({ randomUUID: () => "00000000-0000-4000-8000-000000000099" }));
vi.mock("../../components/ui/Dialog", () => ({
  alert: (...args: unknown[]) => mocks.alert(...args),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => (
    <div data-testid="memory-editor-scroll">{props.children}</div>
  ),
}));
vi.mock("../../components/ui/SheetHeader", () => ({
  SheetHeader: (props: { title: string; onClose?: () => void; accessibilityLabel?: string }) => (
    <header data-testid="memory-editor-header" data-title={props.title}>
      {props.onClose ? (
        <button type="button" aria-label={props.accessibilityLabel} onClick={props.onClose}>
          {props.accessibilityLabel}
        </button>
      ) : null}
    </header>
  ),
}));
vi.mock("../../lib/backHandler", () => ({
  useHardwareBack: (enabled: boolean, handler: () => boolean) => {
    mocks.hardwareBack = enabled ? handler : null;
  },
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("./memoryScreenParts", () => ({
  Action: (props: { label: string; onPress: () => void; disabled?: boolean }) => (
    <button type="button" disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
  Copy: (props: { children?: ReactNode }) => <p>{props.children}</p>,
  Field: (props: { label: string; value: string; onChange: (value: string) => void }) => (
    <input
      aria-label={props.label}
      value={props.value}
      onChange={(e) => props.onChange(e.target.value)}
    />
  ),
  operationId: () => "op-1",
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => mocks.upsert,
}));

const draftStorageAtom = Atom.make<string | null>(null).pipe(Atom.keepAlive);
const draftAtom = Atom.writable(
  (get) => get(draftStorageAtom),
  (ctx, next: { text: string; memoryIds: string[] } | null) => {
    ctx.set(draftStorageAtom, next ? next.text : null);
  },
).pipe(Atom.keepAlive);
const permissionAtom = Atom.make(true).pipe(Atom.keepAlive);
vi.mock("../../state/memory", () => ({
  memoryEnvironment: {
    draftAtom: () => draftAtom,
    upsert: { permissionAtom: () => permissionAtom },
  },
}));

import { MemoryEditor } from "./MemoryEditor";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("MemoryEditor close & exit guards", () => {
  let registry: AtomRegistry.AtomRegistry;
  let host: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    registry = AtomRegistry.make();
    host = document.createElement("div");
    root = createRoot(host);
    mocks.alert.mockReset();
    mocks.upsert.mockReset();
    mocks.dispatch.mockReset();
    mocks.hardwareBack = null;
    mocks.preventRemove = null;
  });

  afterEach(() => {
    act(() => root.unmount());
    registry.dispose();
  });

  it("closes cleanly when untouched, prompts to discard when dirty, and blocks close while a save is pending", async () => {
    const onClose = vi.fn();
    act(() => {
      root.render(
        <RegistryContext.Provider value={registry}>
          <MemoryEditor
            environmentId={EnvironmentId.make("env-1")}
            memorySpaceId={MemorySpaceId.make("00000000-0000-4000-8000-000000000001")}
            scope={{ kind: "user" }}
            onClose={onClose}
          />
        </RegistryContext.Provider>,
      );
    });

    // Standalone header sits outside ScreenScrollView.
    const header = host.querySelector('[data-testid="memory-editor-header"]');
    const scroll = host.querySelector('[data-testid="memory-editor-scroll"]');
    const closeBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Close editor"]');
    expect(header?.contains(closeBtn!)).toBe(true);
    expect(scroll?.contains(closeBtn!)).toBe(false);

    // Clean close -> closes immediately without confirmation.
    act(() => closeBtn?.click());
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(mocks.alert).not.toHaveBeenCalled();

    // Type draft text -> dirty close prompts discard confirmation.
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Memory text"]')!;
    const setVal = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      setVal.call(input, "Keep tests green");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(mocks.preventRemove?.enabled).toBe(true);

    act(() => {
      mocks.hardwareBack?.();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(mocks.alert).toHaveBeenCalledTimes(1);
    expect(mocks.alert.mock.calls[0]?.[0]).toBe("Discard changes?");
    const buttons = mocks.alert.mock.calls[0]?.[2] as Array<{ text: string; onPress?: () => void }>;
    act(() => buttons.find((b) => b.text === "Discard changes")?.onPress?.());
    expect(onClose).toHaveBeenCalledTimes(2);

    // Pending save -> blocks close with "Saving memory" alert.
    const pendingSave = Promise.withResolvers<unknown>();
    mocks.upsert.mockReturnValueOnce(pendingSave.promise);
    const saveBtn = Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === "Save memory",
    );
    act(() => saveBtn?.click());
    mocks.alert.mockClear();
    act(() => closeBtn?.click());
    expect(mocks.alert).toHaveBeenCalledWith(
      "Saving memory",
      "Wait for the save request to finish before closing.",
    );

    // Successful save closes automatically without prompting.
    await act(async () => {
      pendingSave.resolve(AsyncResult.success({ outcome: "accepted" }));
    });
    expect(onClose).toHaveBeenCalledTimes(3);
  });
});
