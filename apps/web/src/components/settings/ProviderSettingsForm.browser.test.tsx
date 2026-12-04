import { acpRegistryClient } from "@goat/provider-acp-registry/client";
import { getTranslationsSnapshot, GTProvider } from "gt-react";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";

import { render } from "../../../test/render";
import { ProviderSettingsForm } from "./ProviderSettingsForm";

it("shows translated ACP choices and saves the registry's original configuration values", async () => {
  const onChange = vi.fn();
  const field = (
    locale: string,
    translations: Awaited<ReturnType<typeof getTranslationsSnapshot>>,
  ) => (
    <GTProvider locale={locale} translations={translations}>
      <ProviderSettingsForm
        definition={acpRegistryClient}
        value={{ agentId: "external-agent" }}
        variant="settings"
        idPrefix="registry"
        onChange={onChange}
      />
    </GTProvider>
  );
  await using screen = await render(field("en", await getTranslationsSnapshot("en")));
  await screen.rerender(field("zh", await getTranslationsSnapshot("zh")));

  await expect
    .element(screen.getByRole("textbox", { name: "注册表代理 ID" }))
    .toHaveValue("external-agent");
  await expect.element(screen.getByPlaceholder("注册表默认值")).toBeVisible();
  const source = screen.getByRole("combobox", { name: "ACP 来源" });
  await expect.element(source).toHaveTextContent("ACP 注册表");
  await source.click();
  await page.getByRole("option", { name: "本地命令" }).click();
  expect(onChange).toHaveBeenCalledWith({ agentId: "external-agent", source: "local" });

  await screen.rerender(field("en", await getTranslationsSnapshot("en")));
  await expect.element(screen.getByRole("combobox", { name: "ACP source" })).toBeVisible();
});
