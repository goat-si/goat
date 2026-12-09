import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import type { DraftComposerAttachment } from "../../lib/composerImages";

const native = vi.hoisted(() => ({
  pickMedia: vi.fn(),
  pickFiles: vi.fn(),
  capture: vi.fn(),
  openSettings: vi.fn(async () => {}),
  alert: vi.fn(),
  release: vi.fn(async () => {}),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Linking: { openSettings: native.openSettings },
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
    actions: ReadonlyArray<{ id: string; title: string }>;
    onPressAction: (event: { nativeEvent: { event: string } }) => void;
    children?: ReactNode;
  }) => (
    <div>
      {props.children}
      {props.actions.map((action) => (
        <button
          key={action.id}
          aria-label={action.title}
          onClick={() => props.onPressAction({ nativeEvent: { event: action.id } })}
        />
      ))}
    </div>
  ),
}));
vi.mock("../../lib/composerImages", () => ({
  pickComposerMedia: native.pickMedia,
  pickComposerFiles: native.pickFiles,
  captureComposerPhoto: native.capture,
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: native.alert }));
vi.mock("../../state/use-composer-drafts", () => ({
  releaseUnusedComposerAttachmentFiles: native.release,
}));
vi.mock("../../components/ComposerAttachmentStrip", () => ({
  ComposerAttachmentStrip: () => null,
}));

import { GoatBotAttachButton } from "./GoatBotComposerAttachments";

const photo = { id: "a1", kind: "image" } as unknown as DraftComposerAttachment;

function setup() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.pickMedia.mockReset();
  native.pickFiles.mockReset();
  native.capture.mockReset();
  native.openSettings.mockClear();
  native.alert.mockReset();
  native.release.mockClear();
}

/** A picker call that answers when the test says so. */
function held() {
  let answer: (value: {
    attachments: DraftComposerAttachment[];
    error?: string;
  }) => void = () => {};
  let fail: (cause: unknown) => void = () => {};
  const promise = new Promise((resolve, reject) => {
    answer = resolve;
    fail = reject;
  });
  return { promise, answer, fail };
}

async function render(maxUploadBytes: number | null) {
  const lifetime = new AbortController();
  const onPicked = vi.fn();
  const intake: number[] = [];
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <GoatBotAttachButton
        disabled={false}
        existingCount={0}
        maxUploadBytes={maxUploadBytes}
        getLifetime={() => lifetime.signal}
        onPicked={onPicked}
        onIntake={(change) => intake.push(change)}
      />,
    ),
  );
  const press = (label: string) =>
    act(async () =>
      (container.querySelector(`[aria-label="${label}"]`) as HTMLButtonElement).click(),
    );
  return {
    container,
    lifetime,
    onPicked,
    intake,
    press,
    unmount: () => act(async () => root.unmount()),
  };
}

it("on a server that takes photos only, the task screen's + offers Photo Library and Take Photo", async () => {
  setup();
  const pick = held();
  native.pickMedia.mockReturnValue(pick.promise);
  const view = await render(null);
  expect(view.container.querySelector('[aria-label="Choose Files"]')).toBeNull();
  expect(view.container.querySelector('[aria-label="Take Photo"]')).not.toBeNull();
  await view.press("Photo Library");
  expect(native.pickMedia).toHaveBeenCalledTimes(1);
  await act(async () => pick.answer({ attachments: [photo] }));
  expect(view.onPicked).toHaveBeenCalledWith([photo], expect.any(AbortSignal));
  expect(view.intake).toEqual([1, -1]);
  await view.unmount();
});

it("on a server that takes files, the task screen's + offers Photo Library and Choose Files", async () => {
  setup();
  const pick = held();
  native.pickFiles.mockReturnValue(pick.promise);
  const view = await render(1_000_000);
  expect(view.container.querySelector('[aria-label="Photo Library"]')).not.toBeNull();
  await view.press("Choose Files");
  expect(native.pickFiles).toHaveBeenCalledTimes(1);
  await act(async () => pick.answer({ attachments: [photo] }));
  expect(view.onPicked).toHaveBeenCalledWith([photo], expect.any(AbortSignal));
  await view.unmount();
});

it("releases a pick that answers after its screen has gone, and adds nothing", async () => {
  setup();
  const pick = held();
  native.pickMedia.mockReturnValue(pick.promise);
  const view = await render(null);
  await view.press("Photo Library");
  view.lifetime.abort();
  await act(async () => pick.answer({ attachments: [photo] }));
  expect(native.release).toHaveBeenCalledWith([photo]);
  expect(view.onPicked).not.toHaveBeenCalled();
  // The pick started while the screen lived; nothing reports its end to a screen that is gone.
  expect(view.intake).toEqual([1]);
  await view.unmount();
});

it("says a pick failed and ends it", async () => {
  setup();
  const pick = held();
  native.pickMedia.mockReturnValue(pick.promise);
  const view = await render(null);
  await view.press("Photo Library");
  await act(async () => pick.fail(new Error("The library is not available.")));
  expect(native.alert).toHaveBeenCalledWith(
    "Could not attach file",
    "The library is not available.",
  );
  expect(view.onPicked).not.toHaveBeenCalled();
  expect(view.intake).toEqual([1, -1]);
  await view.unmount();
});

it("Take Photo adds the captured photo to the message", async () => {
  setup();
  native.capture.mockResolvedValue({ attachments: [photo], error: null, refusal: null });
  const view = await render(1_000_000);
  await view.press("Take Photo");
  expect(native.capture).toHaveBeenCalledWith({ existingCount: 0 });
  expect(view.onPicked).toHaveBeenCalledWith([photo], expect.any(AbortSignal));
  expect(native.alert).not.toHaveBeenCalled();
  expect(view.intake).toEqual([1, -1]);
  await view.unmount();
});

it("Take Photo without camera access explains it and offers Open Settings", async () => {
  setup();
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: "permission-denied" });
  const view = await render(null);
  await view.press("Take Photo");
  expect(view.onPicked).not.toHaveBeenCalled();
  expect(native.alert).toHaveBeenCalledTimes(1);
  const [title, message, buttons] = native.alert.mock.calls[0] as [
    string,
    string,
    Array<{ text: string; onPress?: () => void }>,
  ];
  expect(title).toBe("Camera access needed");
  expect(message).toContain("Open Settings");
  expect(buttons.map((button) => button.text)).toEqual(["Cancel", "Open Settings"]);
  buttons[1]?.onPress?.();
  expect(native.openSettings).toHaveBeenCalledTimes(1);
  expect(view.intake).toEqual([1, -1]);
  await view.unmount();
});

it("Take Photo where there is no camera, as on the iOS Simulator, says so", async () => {
  setup();
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: "camera-unavailable" });
  const view = await render(null);
  await view.press("Take Photo");
  expect(native.alert).toHaveBeenCalledWith(
    "Camera unavailable",
    "This device has no camera to take a photo with. Choose one from your Photo Library instead.",
  );
  expect(view.onPicked).not.toHaveBeenCalled();
  await view.unmount();
});

it("Take Photo cancelled in the camera adds nothing and says nothing", async () => {
  setup();
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: null });
  const view = await render(null);
  await view.press("Take Photo");
  expect(native.alert).not.toHaveBeenCalled();
  expect(view.onPicked).not.toHaveBeenCalled();
  expect(view.intake).toEqual([1, -1]);
  await view.unmount();
});

it("Take Photo refused once on Android says the next tap asks again", async () => {
  setup();
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: "permission-dismissed" });
  const view = await render(null);
  await view.press("Take Photo");
  expect(native.alert).toHaveBeenCalledWith(
    "Camera access needed",
    "Camera access is off. Tap Take Photo again to allow it.",
  );
  await view.unmount();
});

it("Take Photo refused after its chat has gone shows nothing on the chat that replaced it", async () => {
  setup();
  const pick = held();
  native.capture.mockReturnValue(pick.promise);
  const view = await render(null);
  await view.press("Take Photo");
  view.lifetime.abort();
  await act(async () =>
    pick.answer({ attachments: [], error: null, refusal: "permission-denied" } as never),
  );
  expect(native.alert).not.toHaveBeenCalled();
  await view.unmount();
});

it("Take Photo that fails after capture names the failure", async () => {
  setup();
  native.capture.mockResolvedValue({
    attachments: [],
    error: "'IMG_1.JPG' exceeds the 10 MB attachment limit.",
    refusal: null,
  });
  const view = await render(null);
  await view.press("Take Photo");
  expect(native.alert).toHaveBeenCalledWith(
    "Could not take photo",
    "'IMG_1.JPG' exceeds the 10 MB attachment limit.",
  );
  await view.unmount();
});
