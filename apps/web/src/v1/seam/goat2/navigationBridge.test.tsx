// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useNavigate } from "../npm/tanstack-react-router";
import { setV1Location, setV1Navigator } from "./surfaces";
import { resolveV1Navigation } from "../../../ui-state/v1Navigation";

it("keeps the selected settings page when its target clears before location sync", async () => {
  const targets: Array<Parameters<typeof resolveV1Navigation>[0]> = [];
  setV1Location({ pathname: "/settings/providers" });
  setV1Navigator((target) => targets.push(target));
  let navigate!: ReturnType<typeof useNavigate>;
  function Probe() { navigate = useNavigate(); return null; }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<Probe />));
    await act(async () => { await navigate({ to: "/settings/general", hash: "general" }); });
    // The new page's ref handles the target before the location effect updates Providers.
    await act(async () => { await navigate({ hash: "", replace: true }); });
    const context = { bots: [], projects: [] };
    expect(resolveV1Navigation(targets[0]!, context)).toMatchObject({ settingsPath: "/settings/general" });
    expect(targets[1]).toMatchObject({ pathname: "/settings/providers", hashOnly: true });
    expect(resolveV1Navigation(targets[1]!, context)).toBeNull();
  } finally {
    await act(async () => root.unmount());
    setV1Navigator(vi.fn());
  }
});
