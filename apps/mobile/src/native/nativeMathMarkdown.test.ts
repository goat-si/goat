import { expect, it } from "vite-plus/test";
import { nativeMathMarkdown } from "./nativeMathMarkdown";

it("preserves native formulas and Korean in tables, lists and headings", () => {
  const source = String.raw`# $12\mu$
- $1 - p_{\text{peer}}$
- $48 \times 0.25 = \mathbf{12\text{건}}$
- $25 \to 0\text{–}5$
| $1/B$ | $B \approx 3$ |
| --- | --- |
| \(q\) | \[x\] |

$$\lambda_{\text{board}} = \frac{12 + 5 + 5}{3} \approx \mathbf{7.3\text{턴 / 10분}} \quad (\text{PR 담당 라우팅 + 팬아웃 시 } \frac{12 + 1 + 1}{3} \approx \mathbf{4.7\text{턴 / 10분}})$$`;
  expect(nativeMathMarkdown(source)).toBe(source);
});

it("protects prose dollars without touching code, destinations or the next valid pair", () => {
  const code = "\n`$x$` [url](https://example.org/$HOME)\n~~~sh\necho $HOME\n~~~\n```\n$x$\n```";
  const prose = "$10 $5 ~ $10 $loop $cxc-loop $goat:release $HOME $5-$10 $HOME/$PATH";
  expect(nativeMathMarkdown(prose + " $B$" + code)).toBe(prose.replaceAll("$", "\\$") + " $B$" + code);
  expect(nativeMathMarkdown(String.raw`\$10 $x$ `)).toBe(String.raw`\$10 $x$ `);
});

it("never gives md4c an unmatched streaming dollar", () => {
  const source = String.raw`$$\frac{12}{3}$$`;
  for (let i = 1; i < source.length; i++) {
    const prefix = source.slice(0, i);
    expect(nativeMathMarkdown(prefix)).toBe(prefix.replaceAll("$", "\\$"));
  }
});

it("keeps autolinks and code nested in lists intact", () => {
  const text = "<https://api.example.test/users?$select=name>\n\n- ~~~sh\n  echo $HOME\n  ~~~\n\n1. ```\n   $HOME\n   ```\n\n$x$";
  expect(nativeMathMarkdown(text)).toBe(text);
});

it("keeps indented continuations inside a display formula", () => {
  for (const source of ["$$\n    a+b\n$$", "\\[\n    x+y\n\\]"]) {
    expect(nativeMathMarkdown(source)).toBe(source);
  }
});
