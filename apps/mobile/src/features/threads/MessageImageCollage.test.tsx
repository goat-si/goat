import { EnvironmentId, type ChatImageAttachment } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const renderedImages = vi.hoisted(() => [] as Array<Record<string, unknown>>);

vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  View: ({
    children,
    className,
    style,
  }: {
    children?: ReactNode;
    className?: string;
    style?: unknown;
  }) => (
    <div data-class={className} data-style={style ? JSON.stringify(style) : undefined}>
      {children}
    </div>
  ),
}));
vi.mock("./MessageAttachmentImage", () => ({
  MessageAttachmentImage: (props: Record<string, unknown>) => {
    renderedImages.push(props);
    return <span data-attachment-id={String(props.attachmentId)} />;
  },
}));

import {
  MessageImageCollage,
  partitionCollageGridRows,
  resolveCollageLayoutMode,
} from "./MessageImageCollage";

function makeImg(id: string): ChatImageAttachment {
  return {
    type: "image",
    id,
    name: `${id}.png`,
    mimeType: "image/png",
    sizeBytes: 1234,
  };
}

describe("MessageImageCollage", () => {
  it("classifies 1, 2, 3, and 4+ image counts into T3 mobile collage layouts", () => {
    expect(resolveCollageLayoutMode(1)).toBe("single");
    expect(resolveCollageLayoutMode(2)).toBe("pair");
    expect(resolveCollageLayoutMode(3)).toBe("triple");
    expect(resolveCollageLayoutMode(4)).toBe("grid");
    expect(resolveCollageLayoutMode(5)).toBe("grid");
    expect(partitionCollageGridRows([1, 2, 3, 4, 5])).toEqual([[1, 2], [3, 4], [5]]);
  });

  it("renders lone image with naturalAspectRatio enabled and multi-image collages with hairline geometry", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    renderedImages.length = 0;
    act(() =>
      root.render(
        <MessageImageCollage
          environmentId={EnvironmentId.make("env")}
          images={[{ attachment: makeImg("one") }]}
          tileBackgroundClassName="bg-subtle-strong"
          onPressPreview={() => {}}
        />,
      ),
    );
    expect(renderedImages).toHaveLength(1);
    expect(renderedImages[0]?.naturalAspectRatio).toBe(true);

    renderedImages.length = 0;
    act(() =>
      root.render(
        <MessageImageCollage
          environmentId={EnvironmentId.make("env")}
          images={[
            { attachment: makeImg("a") },
            { attachment: makeImg("b") },
            { attachment: makeImg("c") },
          ]}
          tileBackgroundClassName="bg-subtle-strong"
          onPressPreview={() => {}}
        />,
      ),
    );
    expect(renderedImages).toHaveLength(3);
    expect(renderedImages.every((item) => item.naturalAspectRatio !== true)).toBe(true);
    expect(renderedImages.every((item) => item.fill === true)).toBe(true);
    expect(container.querySelectorAll("[data-attachment-id]").length).toBe(3);

    act(() => root.unmount());
  });
});
