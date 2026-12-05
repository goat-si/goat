import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const viewerCapture = vi.hoisted(() => ({
  lastProps: null as Record<string, unknown> | null,
}));

vi.mock("react-native", () => ({
  Modal: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  View: ({
    children,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    accessibilityLabel?: string;
  }) => <div aria-label={accessibilityLabel}>{children}</div>,
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
  }) => (
    <button aria-label={accessibilityLabel} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("react-native-image-viewing", () => ({
  default: (props: Record<string, unknown>) => {
    viewerCapture.lastProps = props;
    const HeaderComponent = props.HeaderComponent as
      | ((header: { imageIndex: number }) => ReactNode)
      | undefined;
    const index = typeof props.imageIndex === "number" ? props.imageIndex : 0;
    return <div>{HeaderComponent ? <HeaderComponent imageIndex={index} /> : null}</div>;
  },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 12, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("../state/mediaActions", () => ({
  useMediaActions: () => ({ actions: [], sharing: false, copying: false, title: undefined }),
}));
vi.mock("./ui/AppText", () => ({ AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span> }));
vi.mock("./ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./ui/Button", () => ({ Button: () => null }));
vi.mock("./ui/ControlPill", () => ({ ControlPill: () => null }));
vi.mock("./ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("./MediaActionsMenu", () => ({ MediaActionsMenu: () => null }));
vi.mock("./MediaSourceCaption", () => ({ MediaSourceCaption: () => null }));
vi.mock("./PdfPreview", () => ({ PdfPreview: () => null }));
vi.mock("../lib/attachmentDownload", () => ({ openAttachmentInViewer: vi.fn() }));

import { FilePreview } from "./FilePreview";

describe("FilePreview / MediaImagePreview", () => {
  it("routes images without actionsSource through MediaImagePreview with swipeToCloseEnabled and gallery counter", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    const onRequestClose = vi.fn();

    const first = { kind: "image" as const, uri: "https://host/1.png", name: "first.png" };
    const second = { kind: "image" as const, uri: "https://host/2.png", name: "second.png" };

    act(() =>
      root.render(
        <FilePreview
          source={{ ...second, gallery: [first, second] }}
          onRequestClose={onRequestClose}
        />,
      ),
    );

    expect(viewerCapture.lastProps?.swipeToCloseEnabled).toBe(true);
    expect(viewerCapture.lastProps?.imageIndex).toBe(1);
    expect(container.textContent).toContain("second.png");
    expect(container.textContent).toContain("2 / 2");

    container.querySelector<HTMLButtonElement>('button[aria-label="Close image"]')?.click();
    expect(onRequestClose).toHaveBeenCalledOnce();

    act(() => root.render(<FilePreview source={first} onRequestClose={onRequestClose} />));
    expect(container.textContent).not.toContain("1 / 1");

    act(() => root.unmount());
  });
});
