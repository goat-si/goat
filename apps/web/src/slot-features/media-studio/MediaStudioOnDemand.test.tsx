// @vitest-environment jsdom
// The model list is a chunk of its own: a popover opened before it arrived still ends with the focus on the chosen model.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import type { MediaModelCapability } from "@goat2/client";
import { MEDIA_STUDIO_PARTS } from "./deferredMediaStudioParts.ts";
import { ModelPicker } from "./MediaStudioOptions.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const model = (modelId: string) => ({ provider: "openai", modelId, displayName: modelId, routeKind: "byok", configured: true, kind: "image", operations: [] }) as unknown as MediaModelCapability;

it("focuses the chosen model when the list arrives after the popover opened", async () => {
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const models = [model("first"), model("second")];
  act(() => root.render(createElement(ModelPicker, { models, model: models[1]!, needsSelection: false, onPick: () => undefined })));
  act(() => container.querySelector<HTMLElement>("[data-media-model-open]")!.click());
  expect(container.querySelector("[role=dialog]")).not.toBeNull();
  expect(container.querySelector("[data-media-model]")).toBeNull();
  await act(async () => { await Promise.all(MEDIA_STUDIO_PARTS.map((part) => part.preload())); });
  expect(document.activeElement?.getAttribute("data-media-model")).toBe("second");
  act(() => root.unmount());
  container.remove();
});
