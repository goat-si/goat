import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import type { MarkdownImageSourceResolver } from "./SelectableMarkdownText.types";
import {
  NonRetryableMarkdownImageError,
  OfflineMarkdownImageError,
  useRetryingImageSource,
} from "./useRetryingImageSource";

let resolveImage: ReturnType<typeof useRetryingImageSource>;

function Probe(props: { readonly resolve: MarkdownImageSourceResolver }) {
  const resolver = useRetryingImageSource(props.resolve);
  useLayoutEffect(() => {
    resolveImage = resolver;
  });
  return null;
}

const sampleOccurrence = {
  id: "img:0:0",
  url: "assets/shot.png",
  altText: "",
  title: "",
  placement: "inline" as const,
};

it("asks the next resolver for an image the previous one could not resolve", async () => {
  const root = createRoot(document.createElement("div"));
  const offline: MarkdownImageSourceResolver = async () => {
    throw new OfflineMarkdownImageError("Markdown image is unavailable");
  };
  await act(async () => root.render(<Probe resolve={offline} />));
  const askedOnce = resolveImage!;

  let source: unknown = "pending";
  const answered = askedOnce(sampleOccurrence).then((value) => {
    source = value;
  });
  await act(async () => {});
  expect(source).toBe("pending");

  const online: MarkdownImageSourceResolver = async (image) => ({
    uri: `https://host/${image.href}`,
  });
  await act(async () => root.render(<Probe resolve={online} />));
  await answered;

  expect(source).toEqual({ uri: "https://host/assets/shot.png" });
  expect(resolveImage).toBe(askedOnce);
  act(() => root.unmount());
});

it("settles terminal errors immediately without hanging", async () => {
  const root = createRoot(document.createElement("div"));
  const blocked: MarkdownImageSourceResolver = async () => {
    throw new NonRetryableMarkdownImageError("Blocked");
  };
  await act(async () => root.render(<Probe resolve={blocked} />));
  const result = await resolveImage!(sampleOccurrence);
  expect(result).toBeUndefined();
  act(() => root.unmount());
});

it("bounds transient retries and settles undefined on exhaustion or unmount", async () => {
  vi.useFakeTimers();
  try {
    const root = createRoot(document.createElement("div"));
    let calls = 0;
    const flaky: MarkdownImageSourceResolver = async () => {
      calls += 1;
      throw new Error("temporary failure");
    };
    await act(async () => root.render(<Probe resolve={flaky} />));

    let settled = false;
    let resolved: unknown = "unset";
    const promise = resolveImage!(sampleOccurrence).then((value) => {
      settled = true;
      resolved = value;
    });
    await act(async () => {});
    expect(calls).toBe(1);
    expect(settled).toBe(false);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(calls).toBe(2);
    expect(settled).toBe(false);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1200);
    });
    await promise;
    expect(calls).toBe(3);
    expect(settled).toBe(true);
    expect(resolved).toBeUndefined();
    act(() => root.unmount());
  } finally {
    vi.useRealTimers();
  }
});
