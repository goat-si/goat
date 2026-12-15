// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
const mock = vi.hoisted(() => ({ retry: vi.fn() }));
vi.mock("./useMobileBoard", () => ({ useMobileBoard: () => ({ state: { status: "error", message: "failed", boardKnown: true }, retry: mock.retry, markRead: vi.fn() }) }));
vi.mock("../../state/entities", () => ({ useQuietThreadShells: () => [] }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (value: string) => value }));
vi.mock("@react-navigation/elements", async () => { const React = await import("react"); return { HeaderHeightContext: React.createContext(0) }; });
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0 }) }));
vi.mock("react-native", () => ({ Platform: { OS: "ios" }, View: ({ children }: any) => <div>{children}</div>, ScrollView: ({ children }: any) => <div>{children}</div>, Text: ({ children }: any) => <span>{children}</span>, Pressable: ({ children, onPress }: any) => <button onClick={onPress}>{children}</button> }));
vi.mock("./MobileBoardPill", () => ({ MobileBoardPill: () => null }));
vi.mock("./MobileBoardSheet", () => ({ MobileBoardSheet: () => null }));
vi.mock("./MobileBoardAdaptiveSplit", () => ({ MobileBoardAdaptiveSplit: () => null }));
vi.mock("./MobileBoardOverview", () => ({ MobileBoardOverview: () => null }));
vi.mock("./MobileBoardAttention", () => ({ MobileBoardAttention: () => null }));
vi.mock("./MobileBoardTimeline", () => ({ MobileBoardTimeline: () => null }));
vi.mock("./MobileBoardSteer", () => ({ MobileBoardSteer: () => null }));
vi.mock("./MobileBoardRescue", () => ({ MobileBoardRescue: () => null }));
import { MobileBoardHost } from "./MobileBoardHost";
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
describe("MobileBoardHost", () => {
  it("offers retry for a known board after an error", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<MobileBoardHost environmentId={EnvironmentId.make("env")} threadId={ThreadId.make("thread")} canOperateThread onTopAccessoryHeight={() => {}} />));
    const button = Array.from(container.querySelectorAll("button")).find(item => item.textContent?.includes("Try again"));
    expect(button).toBeDefined();
    act(() => button!.click());
    expect(mock.retry).toHaveBeenCalledOnce();
    act(() => root.unmount());
  });
});
