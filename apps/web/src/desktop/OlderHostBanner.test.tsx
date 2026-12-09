import { describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { OlderHostBanner } from "./OlderHostBanner.tsx";

vi.mock("./desktopUpdates.ts", () => ({ useDesktopUpdates: () => ({ state: { currentVersion: "2.0.0" } }) }));
vi.mock("../host/desktopHostEndpoint.ts", () => ({
  desktopHostEndpoint: () => ({ wsUrl: "ws://localhost", token: "token", serviceVersion: "1.0.0" }),
  subscribeDesktopHostEndpoint: () => () => {},
}));

describe("OlderHostBanner", () => {
  it("renders the installed service update instruction", () => {
    const html = renderToStaticMarkup(<OlderHostBanner />);
    expect(html).toContain("The GOAT host on this machine (v1.0.0) is older than this app (v2.0.0). Update the host service.");
    expect(html).toContain('role="alert"');
  });
});
