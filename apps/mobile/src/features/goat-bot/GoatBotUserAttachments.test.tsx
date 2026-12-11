import { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/FilePreviewGallery", () => ({
  FilePreviewGallery: (props: { value: ReadonlyArray<{ name?: string }>; children: ReactNode }) => (
    <div data-gallery-count={props.value.length}>{props.children}</div>
  ),
}));
vi.mock("../../components/FilePreviewModal", () => ({
  FilePreviewModal: () => null,
}));
vi.mock("../threads/MessageAttachmentImage", () => ({
  MessageAttachmentImage: (props: {
    attachmentId: string;
    name: string;
    onPressPreview: (source: unknown) => void;
  }) => (
    <button
      type="button"
      data-image-attachment={props.attachmentId}
      onClick={() => props.onPressPreview({ kind: "image", name: props.name })}
    >
      {props.name}
    </button>
  ),
}));
vi.mock("../threads/UserMessageVideo", () => ({
  UserMessageVideo: (props: { uploaded: { id: string; name: string } | null }) => (
    <div data-video-attachment={props.uploaded?.id}>{props.uploaded?.name}</div>
  ),
}));

import { GoatBotUserAttachments } from "./GoatBotUserAttachments";

describe("GoatBotUserAttachments", () => {
  it("renders real image thumbnails in a gallery, inline videos, and compact file labels when connected", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const onPressPreview = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() =>
      root.render(
        <GoatBotUserAttachments
          environmentId={EnvironmentId.make("env-1")}
          messageId="msg-1"
          attachments={[
            { id: "img-1", type: "image", name: "photo.png" },
            { id: "img-2", type: "image", name: "second.jpg" },
            { id: "vid-1", type: "file", name: "demo.mp4" },
            { id: "doc-1", type: "file", name: "notes.txt" },
          ]}
          bodyTextStyle={{ fontSize: 16 }}
          onPressPreview={onPressPreview}
        />,
      ),
    );

    expect(container.querySelector("[data-gallery-count]")?.getAttribute("data-gallery-count")).toBe(
      "2",
    );
    const imgBtn = container.querySelector('[data-image-attachment="img-1"]') as HTMLButtonElement;
    expect(imgBtn?.textContent).toBe("photo.png");
    act(() => imgBtn.click());
    expect(onPressPreview).toHaveBeenCalledWith({ kind: "image", name: "photo.png" });
    expect(container.querySelector('[data-video-attachment="vid-1"]')?.textContent).toBe("demo.mp4");
    expect(container.textContent).toContain("File · notes.txt");
  });

  it("falls back to compact labels when environmentId is null", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() =>
      root.render(
        <GoatBotUserAttachments
          environmentId={null}
          messageId="msg-1"
          attachments={[
            { id: "img-1", type: "image", name: "photo.png" },
            { id: "vid-1", type: "file", name: "demo.mp4" },
          ]}
          bodyTextStyle={{ fontSize: 16 }}
        />,
      ),
    );

    expect(container.textContent).toContain("Photo · photo.png");
    expect(container.textContent).toContain("Video · demo.mp4");
  });
});
