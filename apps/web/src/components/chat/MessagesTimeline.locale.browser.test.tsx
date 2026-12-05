import { EnvironmentId, ProviderInstanceId, RunId } from "@goat/contracts";
import { GTProvider } from "gt-react";
import { expect, it } from "vite-plus/test";
import { render } from "../../../test/render";
import chinese from "../../i18n/translations/zh.json";
import { HandoffRow } from "./V2LifecycleRow";
import { TimelineSentByLabel } from "./TimelineSentByLabel";
import { MessagesTimeline } from "./MessagesTimeline";
import { baseProps, message } from "./MessagesTimeline.browserHarness";

it("shows the elapsed work heading in the selected language", async () => {
  const runId = RunId.make("completed-run");
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh: chinese }}>
      <MessagesTimeline
        {...baseProps()}
        timelineEntries={[
          message("Progress", { role: "assistant", runId }, "progress"),
          message("Done", { role: "assistant", runId }, "final"),
        ]}
      />
    </GTProvider>,
  );
  await expect.element(screen.getByRole("button", { name: /^耗时 .+s$/ })).toBeVisible();
});

it("shows the empty conversation prompt in Chinese", async () => {
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh: chinese }}>
      <MessagesTimeline {...baseProps()} timelineEntries={[]} />
    </GTProvider>,
  );
  await expect.element(screen.getByText("发送一条消息，开始对话。")).toBeVisible();
});

it("translates the fallback sender and pending handoff while preserving model names", async () => {
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh: chinese }}>
      <TimelineSentByLabel
        sender={{ kind: "unrecorded" }}
        destination={null}
        machine={null}
        sentAt=""
        onOpenThread={() => {}}
      />
      <HandoffRow
        environmentId={EnvironmentId.make("locale-test")}
        endpoints={{
          from: [],
          to: { instanceId: ProviderInstanceId.make("codex"), model: "custom-model" },
        }}
        providers={[]}
        pending
      />
    </GTProvider>,
  );
  await expect.element(screen.getByText("来自其他线程")).toBeVisible();
  await expect.element(screen.getByText("等待上下文交接")).toBeVisible();
  await expect.element(screen.getByText("custom-model")).toBeVisible();
});
