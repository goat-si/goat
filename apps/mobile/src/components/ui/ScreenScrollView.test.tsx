// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({ os: "ios" as "ios" | "android", props: null as Record<string, unknown> | null }));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return harness.os;
    },
  },
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({
  NativeScrollView: (props: Record<string, unknown> & { children?: ReactNode }) => {
    harness.props = props;
    return <div>{props.children}</div>;
  },
}));

import { SCREEN_READABLE_MAX_WIDTH, ScreenScrollView } from "./ScreenScrollView";

async function containerStyle(os: "ios" | "android") {
  harness.os = os;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<ScreenScrollView contentContainerStyle={{ padding: 16 }} />));
  await act(async () => root.unmount());
  const style = harness.props?.contentContainerStyle as unknown[];
  return Object.assign({}, ...style.flat().filter(Boolean)) as Record<string, unknown>;
}

describe("ScreenScrollView readable column (Settings on iPad and Android tablets)", () => {
  it("centers a 720 column on every platform, keeping the caller's padding", async () => {
    for (const os of ["ios", "android"] as const) {
      expect(await containerStyle(os)).toMatchObject({
        padding: 16,
        width: "100%",
        maxWidth: SCREEN_READABLE_MAX_WIDTH,
        alignSelf: "center",
      });
    }
    expect(SCREEN_READABLE_MAX_WIDTH).toBe(720);
  });
});
