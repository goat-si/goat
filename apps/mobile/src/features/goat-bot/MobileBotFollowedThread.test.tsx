import { BotId, EnvironmentId, ThreadId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  stop: vi.fn(),
  alert: vi.fn(),
}));

vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  Alert: { alert: mocks.alert },
  Text: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => true }));
vi.mock("../../state/entities", () => ({ useQuietThreadShell: () => ({ title: "Fix CI" }) }));
vi.mock("../../state/channels", () => ({
  channelEnvironment: { stopFollowingThread: { permissionAtom: () => "permission" } },
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.stop }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: {
    readonly label: string;
    readonly disabled?: boolean;
    readonly loading?: boolean;
    readonly onPress: () => void;
  }) => (
    <button
      aria-label={props.label}
      aria-busy={props.loading === true}
      disabled={props.disabled || props.loading}
      onClick={props.onPress}
    >
      {props.label}
    </button>
  ),
}));

import { mobileBotFollowedItems } from "./MobileBotFollowedThread";

const ENV_ID = EnvironmentId.make("machine-1");

it("sends one stop request for a double tap and shows it is working until the host answers", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let answer!: (value: { readonly _tag: "Success"; readonly value: unknown }) => void;
  mocks.stop.mockReturnValue(
    new Promise((resolve) => {
      answer = resolve;
    }),
  );
  const items = mobileBotFollowedItems(
    ENV_ID,
    BotId.make("bot-1"),
    [{ environmentId: ENV_ID, threadId: ThreadId.make("thread-1") }] as never,
    () => undefined,
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(<>{items[1]!.render()}</>));
    const stopButton = () =>
      container.querySelector('[aria-label="Stop following"]') as HTMLButtonElement;

    act(() => {
      stopButton().click();
      stopButton().click();
    });

    expect(mocks.stop).toHaveBeenCalledOnce();
    expect(stopButton().getAttribute("aria-busy")).toBe("true");

    await act(async () => answer({ _tag: "Success", value: undefined }));
    expect(stopButton().getAttribute("aria-busy")).toBe("false");
    expect(mocks.alert).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
