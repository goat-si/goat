import { describe, expect, it } from "vitest";
import { isSafeSvgXml, rasterize } from "./vector-pictures";

describe("vector-pictures SVG sanitization and pixel bounds", () => {
  it("accepts benign inline SVG with internal fragment url(#...)", () => {
    const svg = `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80">
  <defs>
    <linearGradient id="bg"><stop offset="0%" stop-color="#fff"/><stop offset="100%" stop-color="#eee"/></linearGradient>
  </defs>
  <rect width="120" height="80" fill="url(#bg)"/>
  <circle cx="60" cy="40" r="20" fill="#2563eb"/>
</svg>`;
    expect(isSafeSvgXml(svg)).toBe(true);
  });

  it("rejects DOCTYPE, script, foreignObject, SMIL animation, and event handlers", () => {
    expect(
      isSafeSvgXml(
        `<!DOCTYPE svg SYSTEM "http://127.0.0.1/dtd"><svg xmlns="http://www.w3.org/2000/svg"></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(`<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>`),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><img src="http://127.0.0.1/a"/></foreignObject></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"><animate attributeName="x" from="0" to="10"/></rect></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(`<svg xmlns="http://www.w3.org/2000/svg" onload="fetch('http://127.0.0.1')"/>`),
    ).toBe(false);
  });

  it("rejects external href, xlink:href, CSS @import, and obfuscated url(...)", () => {
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1/leak.png" width="10" height="10"/></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="https://evil.example/a.png"/></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><style>@import url(http://127.0.0.1/x.css);</style></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><style>/* comment */ rect { fill: u/*c*/rl("http://127.0.0.1/a"); }</style><rect/></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><rect style="background-image: url(https://evil.example/b.png)"/></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><rect fill="URL(http://127.0.0.1:9999/exfil)"/></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><rect fill="url (http://127.0.0.1:9999/exfil)"/></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><style>@\\69 mport "http://127.0.0.1/a.css";</style></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: image-set("http://127.0.0.1/a.png" 1x); }</style></svg>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<?xml-stylesheet type="text/css" href="http://127.0.0.1:9999/a.css"?><svg xmlns="http://www.w3.org/2000/svg"/>`,
      ),
    ).toBe(false);
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><style><style>rect{fill:#000}</style>@import url(http://127.0.0.1/a.css);</style></svg>`,
      ),
    ).toBe(false);
  });

  it("rejects oversized filter blur DoS and unsafe blobs in rasterize()", async () => {
    expect(
      isSafeSvgXml(
        `<svg xmlns="http://www.w3.org/2000/svg"><filter id="f"><feGaussianBlur stdDeviation="500"/></filter></svg>`,
      ),
    ).toBe(false);

    const refused = await rasterize({
      asset: "evil.svg",
      blob: new Blob([`<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>`], {
        type: "image/svg+xml",
      }),
      size: { width: 100, height: 100 },
    });
    expect(refused).toEqual({ asset: "evil.svg", bitmap: undefined });
  });
});
