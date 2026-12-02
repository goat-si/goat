import { GTProvider } from "gt-react";
import zh from "../../i18n/translations/zh.json";
import { describe, expect, it } from "vite-plus/test";
import { page } from "vite-plus/test/browser";

import { render } from "../../../test/render";
import { UsageModelDialog } from "./UsageModelDialog";

describe("UsageModelDialog", () => {
  it("exposes each stat as its own label and value to screen readers", async () => {
    const modelDialog = (
      <UsageModelDialog
        model={{
          model: "claude-sonnet-4-5",
          provider: "claude",
          costUsd: 2,
          totalTokens: 1_000_000,
          tokens: {
            uncachedInputTokens: 100_000,
            cachedInputTokens: 900_000,
            cacheCreationTokens: 0,
            outputTokens: 0,
            reasoningTokens: 0,
          },
          records: 1,
          unpricedRecords: 0,
          unpricedTokens: 0,
          costShare: 1,
          tokenShare: 1,
        }}
        environments={[]}
        metric="cost"
        chartWindow={{
          days: [],
          hours: [],
          resolution: "day",
          timeZone: "UTC",
          referenceTime: undefined,
          hour12: false,
        }}
        onSetPrice={() => {}}
        onClose={() => {}}
      />
    );
    const inLocale = (locale: string) => (
      <GTProvider locale={locale} translations={{ zh }}>
        {modelDialog}
      </GTProvider>
    );
    await using screen = await render(inLocale("en"));

    const dialog = page.getByRole("dialog");
    for (const [label, value] of [
      ["Cost", "$2.00"],
      ["Tokens", "1M"],
      ["Per 1M tokens", "$2.00"],
      ["Cache hit", "90.0%"],
    ] as const) {
      await expect
        .element(dialog.getByRole("term").getByText(label, { exact: true }))
        .toBeVisible();
      await expect
        .element(dialog.getByRole("definition").getByText(value, { exact: true }).first())
        .toBeVisible();
    }
    await screen.rerender(inLocale("zh"));
    await expect.element(dialog.getByRole("term").getByText("缓存命中率")).toBeVisible();
    await expect
      .element(dialog.getByRole("definition").getByText("100万", { exact: true }))
      .toBeVisible();
    await expect.element(dialog.getByRole("heading", { name: "按类型统计 Token" })).toBeVisible();
  });
});
