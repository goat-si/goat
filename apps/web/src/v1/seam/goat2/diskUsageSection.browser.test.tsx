import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { HostProvider, loadHostFromLocation } from "../../../host/HostProvider";
import { DiskUsageSection } from "../../../settings/storage/DiskUsageSection";
import type { FakeHost } from "../../../host/fakeHost";
import { installDiskUsagePort } from "./diskUsage";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
for (const theme of ["light", "dark"] as const) {
  it(`${theme}: the disk scene shows the host summary and unavailable scan`, async () => {
    await page.viewport(1000, 700);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const previous = location.href;
    history.replaceState(null, "", "?fake=disk-usage");
    const value = await loadHostFromLocation();
    installDiskUsagePort({ watch: (cb) => value.client.watchHostStatus(cb) });
    const host = document.createElement("div");
    host.style.cssText = `width:800px;padding:24px;background:${theme === "dark" ? "#1a1a1a" : "#fff"}`;
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<HostProvider value={value}><DiskUsageSection /></HostProvider>));
      await expect.poll(() => host.textContent).toContain("Running low");
      expect(host.textContent).toContain("18.6 GB free of 93.1 GB");
      expect(host.textContent).toContain("GOAT folders");
      expect(host.textContent).toContain("Storage scanning is not available on this host yet.");
      // No control that can only fail (owner rule "no lying controls"): no Scan again, no Clean up.
      expect(host.textContent).not.toContain("Scan again");
      expect(host.textContent).not.toContain("Clean up");
      expect(host.textContent).not.toContain("Could not load the last scan.");
      await page.screenshot({ element: host, path: `../../../../../../.vitest/disk-usage-${theme}.png` });
      const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
      if (!fake) throw new Error("Missing fake host");
      await act(async () => fake.setDiskUsageSceneLevel("critical"));
      await expect.poll(() => host.textContent).toContain("Almost full");
    } finally {
      await act(async () => root.unmount());
      host.remove(); installDiskUsagePort(null); value.client.close();
      history.replaceState(null, "", previous);
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
    }
  });
}
it("shows no disk section until the host reports status", async () => {
  installDiskUsagePort(null);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<DiskUsageSection />));
    expect(host.textContent).toBe("");
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
