import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ navigate: vi.fn() }));

vi.mock("react-native", () => ({
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly testID?: string;
    readonly accessibilityLabel?: string;
    readonly onPress: () => void;
  }) => (
    <button data-testid={props.testID} aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: mocks.navigate }) }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, values?: Record<string, string>) =>
    source.replace(/\{(\w+)\}/g, (_, key: string) => values?.[key] ?? ""),
}));
vi.mock("../../state/queries", () => ({ useTurnItemDetail: () => ({ data: undefined }) }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({
    environments: [{ environmentId: "bot-home", environmentLabel: "Studio" }],
  }),
}));
vi.mock("./GoatBotMessageParts", () => ({
  GoatBotBotCaption: () => null,
  goatBotRowGap: () => 4,
}));

import { GoatBotArtifactRow } from "./GoatBotArtifactRow";

const row: Extract<GoatBotRow, { kind: "artifact" }> = {
  kind: "artifact",
  id: "w-1",
  createdAt: "2026-12-12T00:00:00.000Z",
  artifact: { artifactId: "art_notes1", title: "Release notes", version: 2 },
  firstInGroup: true,
  groupPosition: "single",
};

afterEach(() => {
  mocks.navigate.mockReset();
  vi.unstubAllGlobals();
});

it("draws the bot's artifact as a chip that opens it in the artifact viewer", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(<GoatBotArtifactRow row={row} environmentId={EnvironmentId.make("bot-home")} />);
    });
    await vi.waitFor(() => expect(container.querySelector('[data-testid="thread-artifact-art_notes1"]')).not.toBeNull());
    const chip = container.querySelector('[data-testid="thread-artifact-art_notes1"]') as HTMLButtonElement;
    expect(chip.textContent).toBe("Release notes");
    expect(chip.getAttribute("aria-label")).toBe("Open Release notes");

    act(() => chip.click());

    expect(mocks.navigate).toHaveBeenCalledWith("ArtifactViewer", {
      environmentId: "bot-home",
      machineLabel: "Studio",
      artifactId: "art_notes1",
      version: 2,
    });
  } finally {
    act(() => root.unmount());
  }
});

it("draws nothing without the environment the artifact lives in", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(<GoatBotArtifactRow row={row} environmentId={null} />);
    });
    expect(container.innerHTML).toBe("");
  } finally {
    act(() => root.unmount());
  }
});
