// @vitest-environment jsdom
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ get: vi.fn(), goBack: vi.fn(), navigate: vi.fn() }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ goBack: mocks.goBack, navigate: mocks.navigate }) }));
vi.mock("react-native", () => ({ View: ({ children }: { children: ReactNode }) => <div>{children}</div>, Pressable: ({ children, onPress }: { children: ReactNode; onPress?: () => void }) => <button onClick={onPress}>{children}</button> }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0 }) }));
vi.mock("../../state/workspace", () => ({ useWorkspaceState: () => ({ environments: [{ environmentId: "env", connectionState: "connected" }] }) }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.get }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children: ReactNode }) => <span>{children}</span> }));
vi.mock("./artifactsClient", () => ({ getArtifactCommand: {} }));
vi.mock("./ArtifactsBrowser", () => ({ ArtifactsBrowser: (props: { initialArtifact: { title: string } }) => <div data-testid="viewer">{props.initialArtifact.title}</div> }));
import { ArtifactViewerScreen } from "./ArtifactViewerScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it("resolves an artifact id from a thread before opening the viewer", async () => {
  mocks.get.mockResolvedValue(AsyncResult.success({ artifact: { artifactId: "art_a", title: "Plan" }, versions: [] }));
  const host = document.createElement("div"); const root = createRoot(host);
  await act(async () => root.render(<ArtifactViewerScreen route={{ params: { environmentId: "env", machineLabel: "Mac", artifactId: "art_a" } }} />));
  expect(mocks.get).toHaveBeenCalledWith({ environmentId: "env", input: { artifactId: "art_a" } });
  expect(host.querySelector('[data-testid="viewer"]')?.textContent).toBe("Plan");
  act(() => root.unmount());
});
