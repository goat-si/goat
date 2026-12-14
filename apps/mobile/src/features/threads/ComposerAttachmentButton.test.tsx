import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const platform = vi.hoisted(() => ({ OS: "android" as "android" | "ios" }));
vi.mock("react-native", () => ({
  Platform: platform,
  Pressable: (props: {
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
    children?: ReactNode;
  }) => (
    <button aria-label={props.accessibilityLabel} disabled={props.disabled} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1 }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
// The native menu shows its actions; a button per action stands for choosing it.
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    actions: ReadonlyArray<{ id: string; title: string; image?: string }>;
    onPressAction: (event: { nativeEvent: { event: string } }) => void;
    children?: ReactNode;
  }) => (
    <div>
      {props.children}
      {props.actions.map((action) => (
        <button
          key={action.id}
          aria-label={action.title}
          data-image={action.image}
          onClick={() => props.onPressAction({ nativeEvent: { event: action.id } })}
        />
      ))}
    </div>
  ),
}));

import { ComposerAttachmentButton } from "./ComposerAttachmentButton";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

async function render(props: {
  supportsFiles: boolean;
  disabled?: boolean;
  onOpenMediaStudio?: () => void;
  persistence?: { enabled: boolean; disabled: boolean; toggle: () => void };
}) {
  const handlers = {
    onPickMedia: vi.fn(async () => {}),
    onPickFiles: vi.fn(async () => {}),
    onTakePhoto: vi.fn(async () => {}),
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<ComposerAttachmentButton {...props} {...handlers} />));
  const choices = () =>
    [...container.querySelectorAll("button")]
      .map((button) => button.getAttribute("aria-label"))
      .filter((label) => label !== "Add attachment");
  const press = (label: string) =>
    act(async () =>
      (container.querySelector(`[aria-label="${label}"]`) as HTMLButtonElement).click(),
    );
  return { handlers, choices, press, container, unmount: () => act(async () => root.unmount()) };
}

it("the thread composer's + offers Take Photo beside the library and files", async () => {
  const view = await render({ supportsFiles: true });
  expect(view.choices()).toEqual(["Photo Library", "Take Photo", "Choose Files"]);
  expect(
    view.container.querySelector('[aria-label="Take Photo"]')?.getAttribute("data-image"),
  ).toBe("camera");
  await view.press("Take Photo");
  expect(view.handlers.onTakePhoto).toHaveBeenCalledTimes(1);
  expect(view.handlers.onPickMedia).not.toHaveBeenCalled();
  await view.unmount();
});

it("on a server that takes photos only, the + still offers Take Photo", async () => {
  const view = await render({ supportsFiles: false });
  expect(view.choices()).toEqual(["Photo Library", "Take Photo"]);
  await view.press("Photo Library");
  expect(view.handlers.onPickMedia).toHaveBeenCalledTimes(1);
  await view.unmount();
});

it("a locked composer's + offers nothing", async () => {
  const view = await render({ supportsFiles: true, disabled: true });
  expect(view.choices()).toEqual([]);
  await view.unmount();
});


it("on iOS, where the menu opens upward from the + and lists its actions bottom-up, Photo Library still ends up on top", async () => {
  platform.OS = "ios";
  try {
    const view = await render({ supportsFiles: true, onOpenMediaStudio: () => {} });
    // The order handed to UIMenu; it shows the last one on top when it opens above the button.
    expect(view.choices()).toEqual(["Media Studio", "Choose Files", "Take Photo", "Photo Library"]);
    await view.press("Photo Library");
    expect(view.handlers.onPickMedia).toHaveBeenCalledTimes(1);
    await view.unmount();
  } finally {
    platform.OS = "android";
  }
});

it("on Android the menu drops down, so Photo Library comes first and Media Studio last", async () => {
  const view = await render({ supportsFiles: true, onOpenMediaStudio: () => {} });
  expect(view.choices()).toEqual(["Photo Library", "Take Photo", "Choose Files", "Media Studio"]);
  await view.unmount();
});

// A JS error that escapes a native menu callback is fatal in a release build (RCTFatal closes the app).
it("a Take Photo that throws or rejects stays inside the menu and the app keeps running", async () => {
  const unhandled: unknown[] = [];
  const onUnhandled = (reason: unknown) => unhandled.push(reason);
  process.on("unhandledRejection", onUnhandled);
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  try {
    const view = await render({ supportsFiles: true });
    view.handlers.onTakePhoto.mockRejectedValueOnce(new Error("camera failed"));
    await view.press("Take Photo");
    view.handlers.onTakePhoto.mockImplementationOnce(() => {
      throw new Error("camera threw");
    });
    await view.press("Take Photo");
    await vi.waitFor(() => expect(warn).toHaveBeenCalledTimes(2));
    expect(view.handlers.onTakePhoto).toHaveBeenCalledTimes(2);
    expect(unhandled).toEqual([]);
    await view.unmount();
  } finally {
    process.off("unhandledRejection", onUnhandled);
    warn.mockRestore();
  }
});

it("toggles persistence from the composer without changing the order of attachments", async () => {
  const toggle = vi.fn();
  const view = await render({ supportsFiles: false, persistence: { enabled: false, disabled: false, toggle } });
  try {
    expect(view.choices()).toEqual(["Photo Library", "Take Photo", "Persistence mode"]);
    await view.press("Persistence mode");
    expect(toggle).toHaveBeenCalledOnce();
  } finally {
    await view.unmount();
  }
});
