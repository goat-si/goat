// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import { expect, it } from "vite-plus/test";
import { SafeGTContext, fallbackTranslate } from "../../i18n/safeGT";
import { render } from "./goatBotScreenTestHarness";
import { GoatBotPersonCaption } from "./GoatBotMessageParts";

it("localizes each closed category in one line and omits unknown reasons", async () => {
  for (const [reason, source] of [
    ["connection", "Lost connection to the computer."],
    ["preparing", "The bot is still getting ready."],
    ["provider", "The provider is unavailable."],
    ["rejected", "The computer rejected the message."],
    ["unknown_delivery", "Could not confirm delivery."],
    ["private secret", null],
    [undefined, null],
  ] as const) {
    const row = { text: "hello", delivery: { state: "failed", clientKey: "k", failureReason: reason } } as never;
    const view = await render(
      <SafeGTContext value={(text, options) => text === source ? `translated: ${text}` : fallbackTranslate(text, options)}>
        <GoatBotPersonCaption row={row} botName="Scout" canSend onRetry={() => {}} />
      </SafeGTContext>,
    );
    const caption = view.container.querySelector('[aria-label^="Reason:"]');
    expect(caption?.textContent ?? null).toBe(source ? `translated: ${source}` : null);
    if (source) {
      expect(caption?.getAttribute("data-lines")).toBe("1");
      expect(caption?.getAttribute("data-ellipsis")).toBe("tail");
      expect(caption?.getAttribute("data-class")).toContain("text-foreground-muted");
      expect(view.container.textContent).toContain("Retry");
    }
    expect(view.container.textContent).not.toContain("private secret");
    await view.unmount();
  }
});
