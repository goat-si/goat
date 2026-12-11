// @vitest-environment jsdom
import {
  BotId,
  EnvironmentId,
  IsoDateTime,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type BotProfile,
  type ModelSelection,
} from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  editable: true,
  colorEditable: true,
  lastNewBotModelProps: null as {
    readonly isMainBot?: boolean;
    readonly onChange: (model: ModelSelection | null) => void;
  } | null,
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () =>
    new Map([
      [
        "env-1",
        {
          serverConfig: {
            environment: {
              capabilities: {
                goatBotTools: true,
                goatBotInstructions: true,
              },
            },
          },
        },
      ],
    ]),
}));
vi.mock("../../state/presentation", () => ({
  environmentPresentations: { presentationsAtom: "presentations" },
}));
vi.mock("./useMobileGoatBotMemberModel", () => ({
  useMobileGoatBotMemberModelEditable: () => ({
    supported: true,
    editable: harness.editable,
    offline: false,
  }),
  useMobileGoatBotColorEditable: () => harness.colorEditable,
}));
vi.mock("./MobileNewBotModel", () => ({
  MobileNewBotModel: (props: {
    readonly isMainBot?: boolean;
    readonly onChange: (model: ModelSelection | null) => void;
  }) => {
    harness.lastNewBotModelProps = props;
    return (
      <button
        data-testid="pick-claude"
        onClick={() =>
          props.onChange({
            instanceId: ProviderInstanceId.make("claudeAgent"),
            model: "claude-opus-5-5",
          })
        }
      >
        Pick Claude
      </button>
    );
  },
}));
vi.mock("./MobileBotProfileSheet", () => ({
  MobileBotProfileSheet: (props: {
    readonly extraChanged?: boolean;
    readonly colorEditable?: boolean;
    readonly isMainBot?: boolean;
    readonly onSubmit: (changes: Record<string, unknown>) => Promise<string | null>;
    readonly children?: ReactNode;
  }) => (
    <div data-extra-changed={String(props.extraChanged)} data-color-editable={String(props.colorEditable)} data-main-bot={String(props.isMainBot)}>
      {props.children}
      <button data-testid="save-bot" onClick={() => void props.onSubmit({})}>
        Save
      </button>
    </div>
  ),
}));

import { MobileBotEditSheet } from "./MobileBotEditSheet";
import type { useMobileBotManage } from "./useMobileBotManage";

const mainBot: BotProfile = {
  botId: BotId.make("main"),
  role: "main",
  name: "GOAT Bot",
  avatar: null,
  purpose: "Main assistant",
  hidden: false,
  state: "active",
  sessionThreadId: ThreadId.make("thread-main"),
  defaultModelSelection: null,
  defaultProjectId: ProjectId.make("proj-1"),
  environmentId: EnvironmentId.make("env-1"),
  createdAt: IsoDateTime.make("2026-12-01T00:00:00.000Z"),
  updatedAt: IsoDateTime.make("2026-12-01T00:00:00.000Z"),
};

it("unlocks model editing for the main bot and submits the chosen model via manage.update", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  harness.editable = true;
  harness.lastNewBotModelProps = null;
  const update = vi.fn(async () => null);
  const manage = {
    canEdit: true,
    connected: true,
    offlineReason: "Offline",
    update,
  } as unknown as ReturnType<typeof useMobileBotManage>;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        <MobileBotEditSheet
          bot={mainBot}
          environmentId={EnvironmentId.make("env-1")}
          manage={manage}
          mainName="GOAT Bot"
          onClose={vi.fn()}
        />,
      ),
    );

    const captured = harness.lastNewBotModelProps as {
      readonly isMainBot?: boolean;
    } | null;
    expect(captured?.isMainBot).toBe(true);
    const pickBtn = container.querySelector<HTMLButtonElement>('[data-testid="pick-claude"]');
    expect(pickBtn).not.toBeNull();
    await act(async () => pickBtn!.click());

    expect(container.querySelector('[data-extra-changed="true"]')).not.toBeNull();
    expect(container.querySelector('[data-color-editable="false"]')).not.toBeNull();
    expect(container.querySelector('[data-main-bot="true"]')).not.toBeNull();

    const saveBtn = container.querySelector<HTMLButtonElement>('[data-testid="save-bot"]');
    await act(async () => saveBtn!.click());

    expect(update).toHaveBeenCalledWith(
      mainBot,
      {},
      {
        instanceId: ProviderInstanceId.make("claudeAgent"),
        model: "claude-opus-5-5",
      },
    );
  } finally {
    await act(async () => root.unmount());
  }
});
