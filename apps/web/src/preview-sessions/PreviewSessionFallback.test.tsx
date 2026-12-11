// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: () => ["https://example.test/attachment.png"] }));
import { PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
it("wipes resolved imageRef fallback when stopped and preserves it for keepLive", async () => {
  const card: PreviewCard = { id: "attachment-stop", target: "Notes", thread: "Task", kind: "desktop", status: "stopped", imageRef: { attachmentId: "attachment", mimeType: "image/png" } as NonNullable<PreviewCard["imageRef"]> };
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<PreviewSessionPicture card={card} />));
    expect(container.querySelector("img")).toBeNull();
    await act(async () => root.render(<PreviewSessionPicture card={{ ...card, keepLive: true }} />));
    expect(container.querySelector("img")?.getAttribute("src")).toBe("https://example.test/attachment.png");
  } finally { await act(async () => root.unmount()); }
});
