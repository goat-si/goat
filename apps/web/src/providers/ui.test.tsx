import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Row } from "./ui.tsx";

describe("provider settings row", () => {
  it("allows a long label to wrap and shrink beside its value and actions", () => {
    const html = renderToStaticMarkup(
      <Row label="A very long translated label" actions={<button>Action</button>}>
        Value
      </Row>,
    );
    const label = html.match(/<div data-settings-field-label="" style="([^"]*)"/);
    expect(label).not.toBeNull();
    expect(label?.[1]).toContain("flex-shrink:1");
    expect(label?.[1]).toContain("min-width:0");
    expect(label?.[1]).toContain("overflow-wrap:anywhere");
  });
});
