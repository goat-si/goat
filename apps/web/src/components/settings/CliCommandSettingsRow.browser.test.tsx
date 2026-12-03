import type { DesktopCliCommandState } from "@goat/contracts";
import { GTProvider } from "gt-react";
import zh from "../../i18n/translations/zh.json";
import { expect, it, vi } from "vite-plus/test";
import { render, stubGlobal } from "../../../test/render";
import { CliCommandSettingsRow } from "./CliCommandSettingsRow";

it.each([false, true])(
  "blocks a shadowed install but permits removal (#27286), installed=%s",
  async (installed) => {
    const state: DesktopCliCommandState = {
      supported: true,
      installedPath: installed ? "/home/test/.local/bin/goat" : null,
      onPath: false,
      launcherPath: "/home/test/.goat/bin/goat",
      shadowedBy: "/usr/local/bin/goat",
    };
    const uninstall = vi.fn(async () => state);
    using _bridge = stubGlobal("desktopBridge", {
      cliCommand: {
        getState: vi.fn(async () => state),
        install: vi.fn(async () => state),
        uninstall,
      },
      getLocalEnvironmentEnabled: () => true,
      getLocalEnvironmentBootstraps: () => [],
    });
    await using screen = await render(<CliCommandSettingsRow />);
    const button = screen.getByRole("button", { name: installed ? "Remove" : "Install" });
    if (installed) {
      await expect.element(button).toBeEnabled();
      await button.click();
      expect(uninstall).toHaveBeenCalledOnce();
    } else {
      await expect.element(button).toBeDisabled();
    }
  },
);

it("localizes the CLI setting and preserves the installation path", async () => {
  const path = "/Users/example/测试 bin/goat";
  const state: DesktopCliCommandState = {
    supported: true,
    installedPath: null,
    onPath: false,
    launcherPath: path,
  };
  using _bridge = stubGlobal("desktopBridge", {
    cliCommand: {
      getState: async () => state,
      install: async () => ({ ...state, installedPath: path, onPath: true }),
      uninstall: async () => state,
    },
  });
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh }}>
      <CliCommandSettingsRow />
    </GTProvider>,
  );
  await expect.element(screen.getByText("goat 命令", { exact: true })).toBeVisible();
  await expect
    .element(screen.getByText("在任意终端输入 goat 即可运行 GOAT 命令行工具。"))
    .toBeVisible();
  await screen.getByRole("button", { name: "安装", exact: true }).click();
  await expect.element(screen.getByText(`已安装到 ${path}。打开新终端即可使用。`)).toBeVisible();
  await screen.getByRole("button", { name: "移除", exact: true }).click();
  await expect.element(screen.getByRole("button", { name: "安装", exact: true })).toBeVisible();
});
