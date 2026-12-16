// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import { GOAT_BOT_CONNECTION_LOST, goatBotSendFailureReason } from "@goat2/client-runtime/goatBot";
import { expect, it } from "vite-plus/test";
import { SafeGTContext, fallbackTranslate } from "../../i18n/safeGT";
import { render } from "./goatBotScreenTestHarness";
import { GoatBotPersonCaption } from "./GoatBotMessageParts";

it("shows a safe failure reason under the actions, and omits absent or unsafe reasons", async () => {
  for (const [input, expected] of [
    ["Pool is preparing", "Pool is preparing"],
    ["Token sk-123", "Token [redacted]"],
    ["at run (file:1:2)", null],
    ["", null],
  ] as const) {
    const reason = goatBotSendFailureReason(input);
    const row = {
      text: "hello",
      delivery: { state: "failed", clientKey: "k", ...(reason ? { failureReason: reason } : {}) },
    } as never;
    const view = await render(
      <GoatBotPersonCaption row={row} botName="Scout" canSend onRetry={() => {}} />,
    );
    const caption = view.container.querySelector('[aria-label^="Reason:"]');
    expect(caption?.textContent ?? null).toBe(expected);
    expect(view.container.textContent).not.toContain("sk-123");
    await view.unmount();
  }
});

it("localizes connection loss", async () => {
  const row = {
    text: "hello",
    delivery: { state: "failed", clientKey: "k", failureReason: GOAT_BOT_CONNECTION_LOST },
  } as never;
  const view = await render(
    <SafeGTContext
      value={(source, options) =>
        source === GOAT_BOT_CONNECTION_LOST ? "연결이 끊겼어요" : fallbackTranslate(source, options)
      }
    >
      <GoatBotPersonCaption row={row} botName="Scout" canSend onRetry={() => {}} />
    </SafeGTContext>,
  );
  expect(view.container.textContent).toContain("연결이 끊겼어요");
  await view.unmount();
});
