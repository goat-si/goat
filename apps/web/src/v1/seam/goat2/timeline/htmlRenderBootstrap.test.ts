import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
// P3-R: the host keeps html.render pages with v1's bootstrap markup copied into the crate
// (crates/goat2-host-assets/src/assets/html_bootstrap.html, include_str! in goat2-host-assets src/html_render/mod.rs). The lifted v1
// injectHtmlRenderBootstrap must still produce exactly those bytes, so a change on either side fails here. The
// placement cases mirror the host's Rust unit test (html_render/scan.rs bootstrap_goes_after_head_outside_inert_content).
import { injectHtmlRenderBootstrap } from "@goat/shared/htmlRender";

const markup = readFileSync(
  fileURLToPath(new URL("../../../../../../../crates/goat2-host-assets/src/assets/html_bootstrap.html", import.meta.url)),
  "utf8",
);
const META = '<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">';

describe("html.render bootstrap", () => {
  it("is byte-identical to the markup the host keeps", () => {
    expect(markup.length).toBe(7729);
    const out = injectHtmlRenderBootstrap("<html><body>x</body></html>");
    expect(out).toBe('<html><head>' + META + markup + "</head><body>x</body></html>");
  });

  it("places it as the host does", () => {
    expect(
      injectHtmlRenderBootstrap('<!doctype html><html><!-- <head> --><head lang="en"><meta charset=utf-8><meta name="viewport" content="x"></head>'),
    ).toBe('<!doctype html><html><!-- <head> --><head lang="en">' + markup + '<meta charset=utf-8><meta name="viewport" content="x"></head>');
    expect(injectHtmlRenderBootstrap("<!DOCTYPE html><p>x")).toBe("<!DOCTYPE html><head>" + META + markup + "</head><p>x");
    expect(injectHtmlRenderBootstrap("<p>x")).toBe("<!doctype html><head>" + META + markup + "</head><p>x");
    expect(injectHtmlRenderBootstrap("<template><head></template><header>")).toBe(
      "<!doctype html><head>" + META + markup + "</head><template><head></template><header>",
    );
  });
});
