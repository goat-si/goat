import { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import type { AssetUrlState } from "../../state/asset-url-state";

const state = vi.hoisted(() => ({
  assetState: { _tag: "Loading" } as AssetUrlState,
  refresh: vi.fn<() => Promise<string | null>>(async () => null),
  lastImageProps: null as Record<string, unknown> | null,
  lastPresentationProps: null as Record<string, unknown> | null,
  lastPressableProps: null as Record<string, unknown> | null,
  imageMountCount: 0,
}));
vi.mock("../../state/assets", () => ({
  useAssetUrl: () => (state.assetState._tag === "Success" ? state.assetState.url : null),
  useAssetUrlState: () => state.assetState,
  useRefreshAssetUrl: () => state.refresh,
}));
vi.mock("expo-image", async () => {
  const { useEffect } = await import("react");
  return {
    Image: (
      props: Record<string, unknown> & { source: { uri: string }; placeholder?: { uri: string } },
    ) => {
      state.lastImageProps = props;
      useEffect(() => {
        state.imageMountCount += 1;
      }, []);
      return <img src={props.source.uri} data-placeholder={props.placeholder?.uri} />;
    },
  };
});
vi.mock("uniwind", () => ({ useResolveClassNames: () => ({}) }));
vi.mock("react-native", () => ({
  View: ({
    children,
    style,
    accessibilityRole,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    style?: unknown;
    accessibilityRole?: string;
    accessibilityLabel?: string;
  }) => (
    <div
      role={accessibilityRole}
      aria-label={accessibilityLabel}
      data-style={style ? JSON.stringify(style) : undefined}
    >
      {children}
    </div>
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
    disabled,
    style,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    disabled?: boolean;
    style?: unknown;
  }) => {
    state.lastPressableProps = { accessibilityLabel, disabled, style };
    return (
      <button
        aria-label={accessibilityLabel}
        disabled={disabled}
        data-style={style ? JSON.stringify(style) : undefined}
        onClick={onPress}
      >
        {children}
      </button>
    );
  },
}));
vi.mock("../../components/FilePreviewGallery", () => ({
  useFilePreviewGallery: () => (value: unknown) => value,
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span>Loading</span>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/NativePresentation", () => ({
  PresentationSource: ({
    children,
    style,
    identifier,
  }: {
    children: ReactNode;
    style?: unknown;
    identifier?: string;
  }) => {
    state.lastPresentationProps = { style, identifier };
    return children;
  },
}));
import { MessageAttachmentImage, clampImageAspectRatio } from "./MessageAttachmentImage";

beforeEach(() => {
  vi.useFakeTimers();
  state.assetState = { _tag: "Loading" };
  state.refresh.mockReset().mockResolvedValue(null);
  state.lastImageProps = null;
  state.lastPresentationProps = null;
  state.lastPressableProps = null;
  state.imageMountCount = 0;
});

afterEach(() => {
  vi.useRealTimers();
});

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

// Each act() flush schedules the next backoff timer, so step through the delays one at a time.
async function exhaustAutoRetries() {
  for (const delay of [600, 1_500, 3_000]) await advance(delay);
}

function renderImage(root: ReturnType<typeof createRoot>, attachmentId: string, name: string) {
  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId={attachmentId}
        name={name}
        mimeType="image/png"
        className="image"
        onPressPreview={() => {}}
      />,
    ),
  );
}

function mountRoot() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  return { container, root: createRoot(container) };
}

it("keeps loading through backoff retries of a transient mint failure and recovers without flashing the error", async () => {
  const { container, root } = mountRoot();
  state.assetState = { _tag: "Failure", reason: "failed" };
  state.refresh
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("https://host/api/assets/recovered.png");
  renderImage(root, "transient-id", "transient.png");

  expect(container.textContent).not.toContain("Image unavailable");
  expect(container.querySelector('[aria-label="Loading transient.png"]')).not.toBeNull();

  await advance(599);
  expect(state.refresh).not.toHaveBeenCalled();
  await advance(1);
  expect(state.refresh).toHaveBeenCalledTimes(1);
  expect(container.textContent).not.toContain("Image unavailable");
  expect(container.querySelector('[aria-label="Loading transient.png"]')).not.toBeNull();

  await advance(1_499);
  expect(state.refresh).toHaveBeenCalledTimes(1);
  await advance(1);
  expect(state.refresh).toHaveBeenCalledTimes(2);
  expect(container.textContent).not.toContain("Image unavailable");
  expect(container.querySelector("img")?.getAttribute("src")).toContain("recovered.png");

  await advance(10_000);
  expect(state.refresh).toHaveBeenCalledTimes(2);
  expect(container.textContent).not.toContain("Image unavailable");
  act(() => root.unmount());
});

it("shows Image unavailable only after three backoff retries fail, then stops retrying", async () => {
  const { container, root } = mountRoot();
  state.assetState = { _tag: "Failure", reason: "failed" };
  renderImage(root, "dead-id", "dead.png");

  await advance(600);
  expect(state.refresh).toHaveBeenCalledTimes(1);
  expect(container.textContent).not.toContain("Image unavailable");
  await advance(1_500);
  expect(state.refresh).toHaveBeenCalledTimes(2);
  expect(container.textContent).not.toContain("Image unavailable");
  await advance(2_999);
  expect(state.refresh).toHaveBeenCalledTimes(2);
  expect(container.textContent).not.toContain("Image unavailable");
  await advance(1);
  expect(state.refresh).toHaveBeenCalledTimes(3);
  expect(container.textContent).toContain("Image unavailable");
  expect(container.querySelector('button[aria-label="Retry dead.png"]')).not.toBeNull();

  await advance(60_000);
  expect(state.refresh).toHaveBeenCalledTimes(3);
  act(() => root.unmount());
});

it.each(["disconnected", "missing-file-access", "tool-image-unavailable"] as const)(
  "shows Image unavailable immediately for terminal %s failures without auto-retrying",
  async (reason) => {
    const { container, root } = mountRoot();
    state.assetState = { _tag: "Failure", reason };
    renderImage(root, `terminal-${reason}`, "terminal.png");
    expect(container.textContent).toContain("Image unavailable");
    await advance(60_000);
    expect(state.refresh).not.toHaveBeenCalled();
    act(() => root.unmount());
  },
);

it("cancels a pending auto-retry timer on unmount and on identity change", async () => {
  const { root } = mountRoot();
  state.assetState = { _tag: "Failure", reason: "failed" };
  renderImage(root, "gone-id", "gone.png");
  await advance(500);
  act(() => root.unmount());
  await advance(60_000);
  expect(state.refresh).not.toHaveBeenCalled();

  const second = mountRoot();
  renderImage(second.root, "first-id", "first.png");
  await advance(500);
  renderImage(second.root, "second-id", "second.png");
  await advance(500);
  expect(state.refresh).not.toHaveBeenCalled();
  await advance(100);
  expect(state.refresh).toHaveBeenCalledTimes(1);
  act(() => second.root.unmount());
  await advance(60_000);
  expect(state.refresh).toHaveBeenCalledTimes(1);
});

it("keeps loading after a decode error while backoff retries run and remounts the image on recovery", async () => {
  const { container, root } = mountRoot();
  state.assetState = { _tag: "Success", url: "https://host/api/assets/slow.png", expiresAt: 999999999 };
  state.refresh
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("https://host/api/assets/slow-renewed.png");
  renderImage(root, "slow-id", "slow.png");
  expect(state.imageMountCount).toBe(1);

  await act(async () => {
    (state.lastImageProps?.onError as (() => void) | undefined)?.();
  });
  expect(state.refresh).not.toHaveBeenCalled();
  expect(container.textContent).not.toContain("Image unavailable");
  expect(container.querySelector('[aria-label="Loading slow.png"]')).not.toBeNull();

  await advance(600);
  expect(state.refresh).toHaveBeenCalledTimes(1);
  expect(container.textContent).not.toContain("Image unavailable");
  await advance(1_500);
  expect(state.refresh).toHaveBeenCalledTimes(2);
  expect(container.textContent).not.toContain("Image unavailable");
  expect(container.querySelector("img")?.getAttribute("src")).toContain("slow-renewed.png");
  expect(state.imageMountCount).toBe(2);
  act(() => root.unmount());
});

it("retains local image pixels while the sent attachment URL is unavailable", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="server-id"
        name="image.png"
        mimeType="image/png"
        className="image"
        handoff={{ uri: "file:///draft.png", aspectRatio: 2 }}
        onPressPreview={() => {}}
      />,
    ),
  );
  expect(container.querySelector("img")?.getAttribute("src")).toBe("file:///draft.png");
  act(() => root.unmount());
});

it("shows error state with Retry button when asset minting fails and calls refreshAssetUrl on press", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.assetState = { _tag: "Failure", reason: "failed" };
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="broken-id"
        name="broken.png"
        mimeType="image/png"
        className="image"
        naturalAspectRatio
        onPressPreview={() => {}}
      />,
    ),
  );
  expect(container.textContent).not.toContain("Image unavailable");
  expect(state.refresh).toHaveBeenCalledTimes(0);
  await exhaustAutoRetries();
  expect(state.refresh).toHaveBeenCalledTimes(3);
  expect(container.textContent).toContain("Image unavailable");
  const retryButton = container.querySelector<HTMLButtonElement>('button[aria-label="Retry broken.png"]');
  expect(retryButton).not.toBeNull();
  state.refresh.mockResolvedValue("https://host/api/assets/renewed.png");
  await act(async () => {
    retryButton?.click();
  });
  expect(state.refresh).toHaveBeenCalledTimes(4);
  expect(container.textContent).not.toContain("Image unavailable");
  expect(container.querySelector("img")?.getAttribute("src")).toContain("renewed.png");
  act(() => root.unmount());
});

it("auto-retries a decode error three times with backoff, then falls back to Retry button", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.assetState = { _tag: "Success", url: "https://host/api/assets/flaky.png", expiresAt: 999999999 };
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="flaky-id"
        name="flaky.png"
        mimeType="image/png"
        className="image"
        onPressPreview={() => {}}
      />,
    ),
  );
  const onError = state.lastImageProps?.onError as (() => void) | undefined;
  expect(onError).toBeTypeOf("function");
  await act(async () => {
    onError?.();
  });
  expect(container.textContent).not.toContain("Image unavailable");
  await exhaustAutoRetries();
  expect(state.refresh).toHaveBeenCalledTimes(3);
  expect(container.textContent).toContain("Image unavailable");
  expect(container.querySelector('button[aria-label="Retry flaky.png"]')).not.toBeNull();
  await advance(60_000);
  expect(state.refresh).toHaveBeenCalledTimes(3);
  act(() => root.unmount());
});

it("applies flex: 1 to PresentationSource and Pressable only when fill is true, never on fixed-size callers", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.assetState = { _tag: "Success", url: "https://host/api/assets/ok.png", expiresAt: 999999999 };
  const container = document.createElement("div");
  const root = createRoot(container);

  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="fixed-id"
        name="fixed.png"
        mimeType="image/png"
        className="h-24 w-24"
        onPressPreview={() => {}}
      />,
    ),
  );
  expect(state.lastPresentationProps?.style).toBeUndefined();
  expect(state.lastPressableProps?.style).toBeUndefined();

  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="collage-id"
        name="collage.png"
        mimeType="image/png"
        className="h-full w-full"
        fill
        onPressPreview={() => {}}
      />,
    ),
  );
  expect(state.lastPresentationProps?.style).toEqual({ flex: 1 });
  expect(state.lastPressableProps?.style).toEqual({ flex: 1 });

  act(() => root.unmount());
});

it("keeps Retrying visible until refresh settles, remounts on unchanged file:// URI, and resets state across LegendList cell reuse", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.assetState = { _tag: "Success", url: "file:///pen/cached.png", expiresAt: 999999999 };
  const pendingRetry = Promise.withResolvers<string | null>();
  state.refresh
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockReturnValueOnce(pendingRetry.promise);

  const container = document.createElement("div");
  const root = createRoot(container);

  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="cell-a"
        name="a.png"
        mimeType="image/png"
        className="image"
        onPressPreview={() => {}}
      />,
    ),
  );
  expect(state.imageMountCount).toBe(1);
  // A decode error runs 3 backoff auto-retries; when all fail the Retry button appears.
  await act(async () => {
    (state.lastImageProps?.onError as (() => void) | undefined)?.();
  });
  await exhaustAutoRetries();
  expect(state.refresh).toHaveBeenCalledTimes(3);
  expect(container.textContent).toContain("Image unavailable");

  // Clicking Retry stays in "Retrying…" without prematurely remounting <ExpoImage>.
  const retryBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Retry a.png"]');
  await act(async () => {
    retryBtn?.click();
  });
  expect(container.textContent).toContain("Retrying…");
  expect(container.querySelector("img")).toBeNull();
  expect(state.refresh).toHaveBeenCalledTimes(4);

  // Resolving with the exact same file:// URI bumps revision key and remounts <ExpoImage>.
  await act(async () => {
    pendingRetry.resolve("file:///pen/cached.png");
  });
  expect(container.querySelector("img")).not.toBeNull();
  expect(state.imageMountCount).toBe(2);

  // Recycling the same component instance to cell-b starts fresh with its own retry budget.
  const secondRetry = Promise.withResolvers<string | null>();
  state.refresh.mockReturnValueOnce(secondRetry.promise);
  act(() =>
    root.render(
      <MessageAttachmentImage
        environmentId={EnvironmentId.make("env")}
        attachmentId="cell-b"
        name="b.png"
        mimeType="image/png"
        className="image"
        onPressPreview={() => {}}
      />,
    ),
  );
  await act(async () => {
    (state.lastImageProps?.onError as (() => void) | undefined)?.();
  });
  await advance(600);
  expect(state.refresh).toHaveBeenCalledTimes(5);
  await act(async () => {
    secondRetry.resolve(null);
  });
  expect(container.textContent).not.toContain("Image unavailable");
  await advance(1_500);
  await advance(3_000);
  expect(state.refresh).toHaveBeenCalledTimes(7);
  expect(container.textContent).toContain("Image unavailable");

  act(() => root.unmount());
});

it("clamps lone image natural aspect ratios to [0.6, 2.0]", () => {
  expect(clampImageAspectRatio(undefined)).toBeCloseTo(4 / 3);
  expect(clampImageAspectRatio(0.2)).toBe(0.6);
  expect(clampImageAspectRatio(5)).toBe(2.0);
  expect(clampImageAspectRatio(1.5)).toBe(1.5);
});

it("retains image identity from draft through pending to sent without crossing environments", async () => {
  const { rememberDraftImage, rememberSentImage, sentImageHandoff } =
    await import("../../lib/sentImageHandoff");
  const image = { uri: "file:///draft-2.png", aspectRatio: 2 };
  rememberDraftImage("environment-a", "draft-image", image);
  const pending = sentImageHandoff("environment-a", "message-1", 0, "draft-image");
  expect(pending).toEqual(image);
  if (!pending) throw new Error("pending image missing");
  rememberSentImage("environment-a", "message-1", 0, pending);
  expect(sentImageHandoff("environment-a", "message-1", 0)).toEqual(image);
  expect(sentImageHandoff("environment-b", "message-1", 0, "draft-image")).toBeUndefined();
});
