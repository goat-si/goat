import { expect, it } from "vite-plus/test";
import { prepareSourceFileDocument, selectableSourceHtml } from "./source-file-document";

it("keeps source text literal and selectable in the Android document", () => {
  const source = prepareSourceFileDocument(
    "\n\tlead\r\n<script>alert(1)</script> &amp; > 😀\u00a0end\n",
  );
  const html = selectableSourceHtml(source.contents, {
    foreground: "#000000",
    selection: "#3366ff",
    fontSize: 14,
    rowHeight: 24,
    wordBreak: true,
  });
  expect(html).toContain('<span id="L1"></span>\n<span id="L2">\tlead</span>');
  expect(html).toContain("&lt;script&gt;alert(1)&lt;/script&gt; &amp;amp; &gt; 😀");
  expect(html).not.toContain("<script>");
  expect(html).toContain("default-src 'none'");
});

it("preserves syntax-highlighted spans and dark color-scheme in the Android selectable document", () => {
  const html = selectableSourceHtml("const x = 1;\n// hi <tag>", {
    foreground: "#e5e7eb",
    selection: "#3b9eff",
    fontSize: 13,
    rowHeight: 20,
    wordBreak: false,
    colorScheme: "dark",
    tokens: [
      [
        { content: "const", color: "#c084fc", fontStyle: 2 },
        { content: " x = 1;", color: "javascript:alert(1)", fontStyle: 0 },
      ],
      [{ content: "// hi <tag>", color: "#6b7280", fontStyle: 1 }],
    ],
  });
  expect(html).toContain('<meta name="color-scheme" content="dark">');
  expect(html).toContain('<span style="color:#c084fc;font-weight:700">const</span>');
  expect(html).not.toContain("javascript:alert");
  expect(html).toContain(" x = 1;");
  expect(html).toContain('<span style="color:#6b7280;font-style:italic">// hi &lt;tag&gt;</span>');
});
