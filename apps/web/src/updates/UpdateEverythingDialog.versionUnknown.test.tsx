// @vitest-environment jsdom
// What a person sees in the Update dialog when the host could not learn a runtime's latest version.
import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import {
  type DialogFixture, setupDialog, studioCheck, hostRuntime, row,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog();
  return dialogFixture.cleanup;
});

describe("Update dialog rows whose latest version is unknown", () => {
  it("leaves them out of the update count and explains them in words", async () => {
    await dialogFixture.openWith(studioCheck());

    const runtimesTab = document.querySelector('[data-fleet-tab="runtimes"] [data-fleet-tab-count]');
    expect(runtimesTab?.textContent).toBe("1");
    expect(document.querySelector("[data-fleet-update-apply]")?.textContent).toBe("Update 1");

    for (const id of ["dev-studio:claude", "dev-studio:cursor"]) {
      const unknown = row(id);
      expect(unknown.querySelector('[data-slot="checkbox"]')?.getAttribute("aria-checked")).toBe("false");
      expect(unknown.textContent).toContain("Could not check the latest version.");
      expect(unknown.querySelector('[role="alert"]')).toBeNull();
    }
    expect(row("dev-studio:codex").querySelector('[data-slot="checkbox"]')?.getAttribute("aria-checked")).toBe("true");
    expect(document.body.textContent).not.toContain("latest_version_unknown");
  });

  it("shows any other internal reason code as a plain sentence", async () => {
    await dialogFixture.openWith({
      ...studioCheck(),
      runtimes: [hostRuntime("pi", { updateAvailable: false, selectable: false, reason: "probe_failed" })],
    });
    act(() => { document.querySelector<HTMLButtonElement>('[data-fleet-tab="runtimes"]')?.click(); });

    expect(row("dev-studio:pi").textContent).toContain("Could not check for updates.");
    expect(document.body.textContent).not.toContain("probe_failed");
  });
});
