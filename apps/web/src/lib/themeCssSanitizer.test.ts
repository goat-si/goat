import { describe, expect, it } from "vitest";
import { exemptProtectedParts, findThemeCssProblem, sanitizeThemeCss, THEME_CSS_MAX_LENGTH } from "./themeCssSanitizer.ts";
import { ThemeCssResourceError } from "@goat2/client/theme-css-errors";

describe("theme CSS sanitizer", () => {
  it.each([
    '@import "https://evil.example/x.css";',
    '[data-slot="sidebar"]{background:url(https://evil.example/x)}',
    '[data-slot="sidebar"]{background:image-set("https://evil.example/x" 1x)}',
    '[data-slot="sidebar"]{background:-webkit-image-set("https://evil.example/x" 1x)}',
    '[data-slot="sidebar"]{background:image("https://evil.example/x")}',
    '[data-slot="sidebar"]{background:cross-fade(url(https://evil.example/x),red)}',
    '[data-slot="sidebar"]{background:element(#x)}',
    '[data-slot="sidebar"]{background:src("https://evil.example/x")}',
    '[data-slot="sidebar"]{background:"https://evil.example/x"}',
  ])("explains unsupported image resources", (css) => {
    expect(() => sanitizeThemeCss(css)).toThrow(ThemeCssResourceError);
  });
  it("scopes permitted styling to the theme root", () => {
    expect(sanitizeThemeCss('[data-slot="sidebar"] { color: #123456; }')).toContain(
      '[data-goat-theme-root] [data-slot="sidebar"]',
    );
  });

  it("scopes approved color variables to the theme root", () => {
    expect(sanitizeThemeCss(":root { --app-theme-canvas: #123456; }")).toBe(
      "[data-goat-theme-root]{--app-theme-canvas:#123456}",
    );
  });

  it("safely revalidates CSS already scoped by the server", () => {
    const css = sanitizeThemeCss('[data-slot="sidebar"]{color:red}');
    expect(sanitizeThemeCss(css)).toBe(css);
  });

  it.each([
    '@import "https://evil.example/x.css";',
    "@font-face { font-family: bad; src: url(https://evil.example/x.woff); }",
    "@namespace svg url(https://evil.example);",
    '[data-slot="sidebar"] { background: url(https://evil.example/x); }',
    '[data-slot="sidebar"] { background: u\\72l(https://evil.example/x); }',
    '[data-slot="sidebar"] { color: expression(alert(1)); }',
    '[data-slot="sidebar"] { behavior: url(#x); }',
    '[data-slot="sidebar"] { -moz-binding: url(#x); }',
    ":root { --app-theme-canvas: var(--untrusted); }",
    '[data-slot="sidebar"] + body { color: red; }',
    ":root { color: red; }",
    "html { color: red; }",
    "body { color: red; }",
    '[data-slot="sidebar"] { animation: pulse 1s infinite; }',
    '[data-slot="sidebar"] { color: red; }'.repeat(THEME_CSS_MAX_LENGTH),
    '[data-slot="button"] { opacity: 0; }',
    '[data-slot="button"] { color: transparent; }',
    '[data-slot="button"] { color: rgb(0 0 0 / 10%); }',
    '[data-slot="button"] { display: none; }',
    '[data-slot="button"] { box-shadow: 0 0 0 9999px red; }',
    '[data-slot="button"] { border: 400px solid red; }',
    ".panel { color: red; }",
    ":not(.chat-markdown) { color: red; }",
    "goat2-appearance-guard { color: red; }",
    '[data-slot="button"] goat2-appearance-guard { color: red; }',
    '[data-approval] [data-slot="button"] { color: red; }',
    '[data-slot="input"][value^="a"] { color: red; }',
    '[data-slot="input"] { background: url(/api/assets/x.png); }',
    '[data-slot="input"] { background: url(data:text/html,x); }',
    '[data-slot="input"] { & .x { color: red; } }',
    "@media (scripting: none) { .chat-markdown { color: red; } }",
    "@layer x { .chat-markdown { color: red; } }",
  ])("rejects unsafe or oversized CSS: %.60s", (css) => {
    expect(() => sanitizeThemeCss(css)).toThrow();
  });

  it.each([
    ['[data-mark-rank="1"] { background: gold; border-radius: 3px; font-weight: 700 }', '[data-goat-theme-root] [data-mark-rank="1"]'],
    ['.dark .chat-markdown [data-mark-tone="good"]:hover { color: #0f0 }', "[data-goat-theme-root].dark .chat-markdown"],
    ["[data-has-mark-rank] .chat-markdown-codeblock { box-shadow: 0 2px 8px rgb(0 0 0 / 20%) }", "[data-has-mark-rank]"],
    ['.composer-tiptap { background-image: url("data:image/png;base64,AA==") }', "data:image/png"],
    [".chat-markdown { background-image: linear-gradient(red, blue); font-family: \"D2Coding\", serif }", "D2Coding"],
    ["@media (prefers-contrast: more) { .chat-markdown { color: var(--fg-primary) } }", "@media (prefers-contrast:more){"],
  ])("accepts what the host accepts: %.60s", (css, expected) => {
    expect(sanitizeThemeCss(css)).toContain(expected);
    expect(findThemeCssProblem(css)).toBeNull();
    // The stored text is what the person wrote. Showing the scoped text again gives the same rules.
    expect(sanitizeThemeCss(sanitizeThemeCss(css))).toBe(sanitizeThemeCss(css));
  });

  it.each([
    [".chat-markdown {\n  color: red;\n  display: none;\n}", { code: "hidden", detail: "display", line: 3, column: 3 }],
    [".chat-markdown {}\n@import url(x.css);", { code: "resource", detail: "@import", line: 2, column: 1 }],
    [".chat-markdown {}\n.other { color: red }", { code: "selector", detail: ".other", line: 2, column: 1 }],
    [".chat-markdown { flex: 1 }", { code: "property", detail: "flex", line: 1, column: 18 }],
  ])("says where the problem is", (css, problem) => {
    expect(findThemeCssProblem(css)).toEqual(problem);
  });

  it("counts UTF-8 bytes, as the host does", () => {
    expect(findThemeCssProblem("/*" + "가".repeat(THEME_CSS_MAX_LENGTH / 3) + "*/")?.code).toBe("size");
    expect(findThemeCssProblem("/*" + "a".repeat(THEME_CSS_MAX_LENGTH - 10) + "*/")).toBeNull();
  });
});

describe("text and icons stay visible", () => {
  it.each([
    "color: color-mix(in srgb, transparent, transparent)",
    "color: color-mix(in srgb, red 1%, blue 1%)",
    "color: color-mix(in srgb, red, transparent)",
    "color: rgb(0 0 0 / 5%)",
    "color: lab(50% 0 0 / 0)",
    "color: var(--color-transparent)",
    "color: var(--app-theme-text, transparent)",
    "color: oklab(0.5 0 0 / 0.1)",
    "stroke: none",
    "fill: transparent",
    "color: #888; background: #888",
    "color: #fff; background-color: #fefefe",
  ])("refuses %s", (declarations) => {
    expect(findThemeCssProblem(`[data-slot="button"] { ${declarations} }`)).not.toBeNull();
  });

  it.each([
    "color: red",
    "fill: none",
    "color: initial",
    "color: lab(50% 0 0)",
    "color: oklab(0.5 0 0 / 0.9)",
    "color: var(--secondary-label)",
    "color: color-mix(in srgb, red 40%, blue 60%)",
    "color: currentColor",
    "color: inherit",
    "color: #112233cc",
    "color: var(--app-theme-accent)",
    "color: var(--fg-primary)",
    "color: color-mix(in srgb, var(--app-theme-text) 80%, black)",
    "fill: oklch(0.6 0.1 200)",
    "color: #fff; background: #1d4ed8",
    "color: #111; background: transparent",
  ])("accepts %s", (declarations) => {
    expect(findThemeCssProblem(`[data-slot="button"] { ${declarations} }`)).toBeNull();
  });
});

describe("lengths stay in sight", () => {
  it.each([
    "border-width: var(--container-7xl)",
    "border: var(--container-7xl) solid #fff",
    "border: var(--container-7xl)",
    "border: 1px var(--a) var(--b)",
    "outline: var(--container-7xl) solid #fff",
    "outline-width: var(--container-7xl)",
    "letter-spacing: var(--container-7xl)",
    "line-height: var(--container-7xl)",
    "box-shadow: 0 0 0 var(--container-7xl) #fff",
    "box-shadow: 0 0 0 1px red, 0 0 var(--container-7xl) #fff",
    "text-shadow: 0 0 var(--container-7xl)",
  ])("refuses %s", (declaration) => {
    expect(findThemeCssProblem(`[data-goat2-composer] { ${declaration} }`)?.code).toBe("hidden");
  });
  it.each([
    "border: 1px solid var(--border)",
    "border: thin solid var(--border-subtle)",
    "border-color: var(--border)",
    "outline: 2px solid var(--ring)",
    "box-shadow: 0 0 0 1px var(--border)",
    "box-shadow: var(--shadow-xl)",
    "text-shadow: 0 1px 2px var(--border)",
    "line-height: 1.6",
  ])("accepts %s", (declaration) => {
    expect(findThemeCssProblem(`[data-goat2-composer] { ${declaration} }`)).toBeNull();
  });
});

describe("a stylesheet's own color roles", () => {
  it.each([
    ":root { --app-theme-accent: transparent }",
    ":root { --app-theme-text: rgb(0 0 0 / 1%) }",
    ":root { --app-theme-text: #fff; --app-theme-canvas: #fefefe }",
    ":root { --app-theme-message-action: #fff; --app-theme-message-action-foreground: #fff }",
  ])("refuses %s", (css) => {
    expect(findThemeCssProblem(css)?.code).toBe("hidden");
  });
  it("accepts a translucent surface and readable text", () => {
    expect(findThemeCssProblem(":root { --app-theme-canvas: #fff; --app-theme-text: #111; --app-theme-border: rgb(0 0 0 / 8%) }")).toBeNull();
  });
});

describe("protected parts", () => {
  const floating = '<unprotected>:where([data-slot$="-popup"])';
  const exempt = (css: string) => exemptProtectedParts(sanitizeThemeCss(css)).replace(/:where\(:not\(:is\(.*?\) \*\)\)/g, "<unprotected>");
  it.each([
    ['[data-slot="button"] svg *{stroke:red}', '[data-goat-theme-root] [data-slot="button"] svg *<unprotected>{stroke:red}'],
    [".chat-markdown a::before{color:red}", "[data-goat-theme-root] .chat-markdown a<unprotected>::before{color:red}"],
    [":root{--app-theme-text:#111}", "[data-goat-theme-root]{--app-theme-text:#111}"],
  ])("%s", (css, painted) => {
    expect(exempt(css)).toBe(painted);
  });
  it("lets only popups cast a wide shadow, so nothing beside a request covers it", () => {
    const wide = "0 32px 0 32px #fff,32px 0 0 32px #fff";
    expect(exempt(`[data-goat2-composer] *{box-shadow:${wide};color:red}`)).toBe(
      `[data-goat-theme-root] [data-goat2-composer] *<unprotected>{color:red}[data-goat-theme-root] [data-goat2-composer] *${floating}{box-shadow:${wide}}`,
    );
    expect(exempt(".chat-markdown{box-shadow:var(--shadow-xl)}")).toContain(floating);
    expect(exempt(".chat-markdown{outline:16px solid #fff}")).toContain(floating);
    expect(exempt(".chat-markdown{text-shadow:0 0 30px #fff}")).toContain(floating);
    for (const near of ["0 1px 2px #0003", "0 0 0 4px red", "inset 0 0 0 30px red", "none"]) {
      expect(exempt(`.chat-markdown{box-shadow:${near}}`), near).not.toContain(floating);
    }
  });
  it("covers each selector of a list, inside @media too", () => {
    expect(exempt("@media (hover){.chat-markdown,[data-mark-rank]:hover{color:red}}").match(/<unprotected>/g)).toHaveLength(2);
  });
});
