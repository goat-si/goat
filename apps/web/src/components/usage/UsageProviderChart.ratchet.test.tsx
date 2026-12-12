import { expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { UsageProviderChart } from "./UsageProviderChart";

it("preserves the exact SVG line path", () => {
  const html = renderToStaticMarkup(<UsageProviderChart providers={["codex"]} days={["2026-01-01", "2026-01-02"]} daily={[]} hours={[]} hourly={[]} metric="tokens" referenceTime={undefined} resolution="day" timeZone="UTC" hour12={false} />);
  expect(html).toContain('d="M0.00,260.00 C320.00,260.00 640.00,260.00 960.00,260.00"');
});
