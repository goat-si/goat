import { describe, expect, it } from "vitest";
import { validateCallbackTarget } from "./oauth.ts";
import { CUSTOM_SCHEME_ALLOWLIST } from "./oauthState.ts";

// The package compiles with `types: []`, so Node built-ins are loaded untyped.
interface NodeFs {
  readFileSync(path: URL, encoding: "utf8"): string;
}

async function loadFs(): Promise<NodeFs> {
  return (await import("node:fs" as string)) as NodeFs;
}

function parseRustConnectorMobileSchemes(source: string): string[] {
  const match =
    /pub\s+const\s+CONNECTOR_MOBILE_SCHEMES\s*:\s*\[&str;\s*(\d+)\]\s*=\s*\[([\s\S]*?)\];/.exec(
      source,
    );
  const lenText = match?.[1];
  const body = match?.[2];
  if (lenText === undefined || body === undefined) {
    throw new Error(
      "Could not find CONNECTOR_MOBILE_SCHEMES in crates/goat2-contracts/src/connector.rs",
    );
  }
  const declaredLen = Number.parseInt(lenText, 10);
  const entries: string[] = [];
  for (const m of body.matchAll(/"([^"]+)"/g)) {
    const scheme = m[1];
    if (scheme !== undefined) {
      entries.push(scheme);
    }
  }
  if (entries.length !== declaredLen || entries.length === 0) {
    throw new Error(
      `Expected ${declaredLen} entries in CONNECTOR_MOBILE_SCHEMES, parsed ${entries.length}`,
    );
  }
  return entries;
}

describe("OAuth custom scheme allowlist parity with the Rust contract", () => {
  it("keeps CUSTOM_SCHEME_ALLOWLIST in exact parity with Rust CONNECTOR_MOBILE_SCHEMES", async () => {
    const fs = await loadFs();
    const rustSource = fs.readFileSync(
      new URL("../../../crates/goat2-contracts/src/connector.rs", import.meta.url),
      "utf8",
    );
    const rustSchemes = parseRustConnectorMobileSchemes(rustSource);
    const expectedAllowlist = rustSchemes.map((scheme) => `${scheme}://oauth/callback`);

    expect([...CUSTOM_SCHEME_ALLOWLIST]).toEqual(expectedAllowlist);
    expect(CUSTOM_SCHEME_ALLOWLIST.has("goat://oauth/callback")).toBe(false);
    for (const target of expectedAllowlist) {
      expect(validateCallbackTarget(target)).toEqual({ kind: "custom_scheme", raw: target });
    }
  });
});
