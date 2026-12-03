import { GTProvider } from "gt-react";
import { expect, it } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";

import "~/index.css";
import { render } from "../../../test/render";
import chinese from "../../i18n/translations/zh.json";
import { TooltipProvider } from "../ui/tooltip";
import { PanelLayoutControls } from "./PanelLayoutControls";

it("updates toolbar labels and hover hints when switching languages, retaining keybindings", async () => {
  const toolbar = (locale: string) => (
    <GTProvider locale={locale} translations={{ zh: chinese }}>
      <TooltipProvider>
        <PanelLayoutControls
          terminalAvailable
          terminalOpen={false}
          terminalShortcutLabel="⌘J"
          threadPanelOpen={false}
          threadPanelPresentation="inline"
          threadPanelShortcutLabel={null}
          rightPanelAvailable={false}
          rightPanelOpen={false}
          rightPanelShortcutLabel={null}
          onToggleThreadPanel={() => {}}
          onToggleTerminal={() => {}}
          onToggleRightPanel={() => {}}
        />
      </TooltipProvider>
    </GTProvider>
  );
  await using screen = await render(toolbar("en"), { router: false });
  await expect
    .element(screen.getByRole("button", { name: "Toggle terminal drawer" }))
    .toBeVisible();
  await screen.rerender(toolbar("zh"));
  const terminal = screen.getByRole("button", { name: "显示或隐藏终端面板" });
  await userEvent.hover(terminal);
  await expect.element(page.getByText("显示或隐藏终端面板 (⌘J)", { exact: true })).toBeVisible();
  await expect
    .element(screen.getByRole("button", { name: "显示或隐藏线程详情面板" }))
    .toBeVisible();
  await expect.element(screen.getByRole("button", { name: "显示或隐藏右侧面板" })).toBeDisabled();
});
