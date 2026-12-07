import { describe, expect, it } from "vitest";

import { readHtmlRenderImageRequest } from "./htmlRender.ts";

// The app bundles this copy (`@goat/shared/htmlRender`) for BrowserDocumentFrame's image lightbox.
describe("app copy of readHtmlRenderImageRequest", () => {
  const image = (src: string) => ({ type: "goat/open-image", src, name: "Chart" });

  it("opens inline images", () => {
    expect(readHtmlRenderImageRequest(image("data:image/png;base64,AA"))).toEqual({
      images: [{ src: "data:image/png;base64,AA", name: "Chart" }],
      index: 0,
    });
  });

  it("refuses remote images so a page cannot make the app fetch a URL", () => {
    expect(readHtmlRenderImageRequest(image("https://example.com/a.png"))).toBeUndefined();
    expect(readHtmlRenderImageRequest(image("http://example.com/a.png"))).toBeUndefined();
  });
});
