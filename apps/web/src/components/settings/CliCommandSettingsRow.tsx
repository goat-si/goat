import type { DesktopCliCommandState } from "@goat/contracts";
import { useGT } from "gt-react";
import { useEffect, useState } from "react";

import { Button } from "../ui/button";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { SettingsRow } from "./settingsLayout";
import { useTranslatedSearchableSetting } from "./useTranslatedSearchableSetting";

export function CliCommandSettingsRow() {
  const gt = useGT();
  const setting = useTranslatedSearchableSetting();
  const bridge = typeof window === "undefined" ? undefined : window.desktopBridge?.cliCommand;
  const [state, setState] = useState<DesktopCliCommandState | null>(null);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    if (!bridge) return;
    let cancelled = false;
    void bridge
      .getState()
      .then((next) => {
        if (!cancelled) setState(next);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [bridge]);

  const change = (action: "install" | "uninstall") => {
    if (!bridge || pending) return;
    setPending(true);
    void bridge[action]()
      .then(setState)
      .catch((error: unknown) => {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title:
              action === "install" ? gt("Could not install goat") : gt("Could not remove goat"),
            description: error instanceof Error ? error.message : gt("Something went wrong."),
          }),
        );
      })
      .finally(() => setPending(false));
  };

  if (!bridge || !state?.supported) return null;
  const installed = state.installedPath !== null;
  const description = state.shadowedBy
    ? gt("Another goat at {path} runs first in a new terminal. Remove it to use GOAT's.", {
        path: state.shadowedBy,
      })
    : !installed
      ? gt("Run GOAT's CLI as goat from any terminal.")
      : state.onPath
        ? gt("Installed at {path}. Open a new terminal to use it.", { path: state.installedPath })
        : gt(
            "Installed at {path}, which is not on your PATH yet. Add its folder to your PATH to run goat.",
            {
              path: state.installedPath,
            },
          );

  return (
    <SettingsRow
      {...setting("cli-command")}
      description={description}
      control={
        <Button
          size="sm"
          variant="outline"
          disabled={pending || (!installed && Boolean(state.shadowedBy))}
          onClick={() => change(installed ? "uninstall" : "install")}
        >
          {installed ? gt("Remove") : gt("Install")}
        </Button>
      }
    />
  );
}
