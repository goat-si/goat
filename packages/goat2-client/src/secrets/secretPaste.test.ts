import { describe, expect, it } from "vitest";

import {
  detectPastedSecrets,
  isKeyShaped,
  mayContainPastedSecret,
  readSingleSecretPaste,
  scanPastedSecrets,
  type PastedSecretScanStats,
} from "./secretPaste.ts";

const body = (length: number) => "aB3dE5gH7jK9mN1pQ2rS4tU6vW8xY0z".repeat(4).slice(0, length);
const upper = "ABCDEFGH12345678";
const found = (text: string) =>
  detectPastedSecrets(text).map((span) => ({
    kind: span.kind,
    value: text.slice(span.start, span.end),
    name: span.suggestedName,
  }));

describe("detectPastedSecrets", () => {
  it.each([
    ["anthropic", "sk-ant-api03-" + body(40)],
    ["openrouter", "sk-or-v1-" + body(40)],
    ["openai", "sk-proj-" + body(40)],
    ["github", "ghp_" + body(36)],
    ["github", "github_pat_" + body(40)],
    ["google", "AIza" + body(35)],
    ["google", "AQ." + body(24) + ".x-" + body(8)],
    ["slack", "xoxb-1234567890-" + body(24)],
    ["stripe", "sk_live_" + body(24)],
    ["aws", "AKIA" + upper],
    ["groq", "gsk_" + body(48)],
    ["xai", "xai-" + body(40)],
    ["npm", "npm_" + body(36)],
    ["huggingface", "hf_" + body(34)],
    ["sendgrid", "SG." + body(22) + "." + body(43)],
    ["linear", "lin_api_" + body(40)],
  ])("finds a %s key inside a sentence and leaves the full stop", (kind, key) => {
    expect(found("Use " + key + ". Thanks").map((hit) => [hit.kind, hit.value])).toEqual([[kind, key]]);
  });

  it("ignores short, embedded and look-alike text", () => {
    for (const text of [
      "sk-short",
      "task-force-one-is-ready-to-go-now",
      "disk-usage-report-for-the-last-month",
      "AKIA" + upper + "9",
      "AKIAlowercaseletters",
      "MAX_TOKENS=4096000",
      "KEYBOARD=qwertyuiop",
      "",
    ]) {
      expect(found(text)).toEqual([]);
    }
  });

  it("reads quoted, exported, commented and CRLF .env lines", () => {
    const text = [
      'export DB_PASSWORD="correct horse battery"',
      "SESSION_SECRET=s3cr3t-value # rotate monthly",
      "  API_TOKEN = 'abc123def456'",
      "PORT=8080",
    ].join("\r\n");
    expect(found(text).map((hit) => [hit.name, hit.value])).toEqual([
      ["DB_PASSWORD", "correct horse battery"],
      ["SESSION_SECRET", "s3cr3t-value"],
      ["API_TOKEN", "abc123def456"],
    ]);
  });

  it("uses the variable name for a provider key", () => {
    const key = "sk-ant-" + body(40);
    expect(found("MY_CLAUDE=" + key)).toEqual([{ kind: "anthropic", value: key, name: "MY_CLAUDE" }]);
  });

  it("skips references, placeholders and empty values", () => {
    for (const value of ["", "${OTHER}", "$OTHER_KEY", "<your-key-here>", "[secret:API_KEY]", "vault:API_KEY", "op://a/b/c"]) {
      expect(found("API_KEY=" + value)).toEqual([]);
    }
  });

  it("leaves public variables alone but still catches a private key put in one", () => {
    const google = "AIza" + body(35);
    const text = "NEXT_PUBLIC_MAPS_KEY=" + google + "\nVITE_API_KEY=public-value-1\n";
    const scan = scanPastedSecrets(text);
    expect(scan.secrets).toEqual([]);
    expect(scan.publicValues.map((span) => text.slice(span.start, span.end))).toEqual([google, "public-value-1"]);
    expect(found("VITE_CLAUDE_KEY=sk-ant-" + body(40))).toHaveLength(1);
  });

  it("never shows a key-shaped variable name as a name", () => {
    const left = "ghp_" + body(36);
    const right = "ghp_" + body(36).split("").reverse().join("");
    const hits = found(left + "=" + right);
    expect(hits.map((hit) => hit.value)).toEqual([left, right]);
    for (const hit of hits) expect(hit.name).toBe("GITHUB_TOKEN");
    expect(isKeyShaped(left)).toBe(true);
    const plain = detectPastedSecrets(left + "=plain-password-1");
    expect(plain).toHaveLength(1);
    expect(plain[0]?.envName).toBeUndefined();
    expect(JSON.stringify(plain)).not.toContain(left);
  });

  it.each([
    ["repeated prefixes", (n: number) => "sk-".repeat(n / 3)],
    ["repeated assignments", (n: number) => "A_KEY=".repeat(n / 6)],
    ["one long token", (n: number) => "a".repeat(n)],
    ["open quotes", (n: number) => 'KEY="\n'.repeat(n / 6)],
    ["dots", (n: number) => "AQ." + ".".repeat(n)],
    ["blank lines", (n: number) => "\n".repeat(n)],
  ])("visits each character a fixed number of times for %s", (_name, build) => {
    const cost = (size: number) => {
      const stats: PastedSecretScanStats = { visited: 0 };
      const text = build(size);
      scanPastedSecrets(text, stats);
      return stats.visited / Math.max(1, text.length);
    };
    expect(cost(1_200_000)).toBeLessThanOrEqual(6);
    expect(cost(1_200_000)).toBeLessThanOrEqual(cost(60_000) * 1.05);
  });
});

describe("mayContainPastedSecret", () => {
  it("is true for everything the scan can find and false for ordinary text", () => {
    for (const text of ["x sk-ant-" + body(40), "db_password = hunter22", "AKIA" + upper]) {
      expect(detectPastedSecrets(text)).toHaveLength(1);
      expect(mayContainPastedSecret(text)).toBe(true);
    }
    expect(mayContainPastedSecret("const total = price * count;")).toBe(false);
  });
});

describe("readSingleSecretPaste", () => {
  it("splits NAME=value and names a bare key", () => {
    const key = "sk-ant-" + body(40);
    expect(readSingleSecretPaste("DEPLOY_HOOK=hunter2")).toEqual({ name: "DEPLOY_HOOK", value: "hunter2" });
    expect(readSingleSecretPaste(" " + key + "\n")).toEqual({ name: "ANTHROPIC_API_KEY", value: key });
  });

  it("returns null for several secrets, plain text and references", () => {
    expect(readSingleSecretPaste("A_KEY=abcdef1\nB_KEY=abcdef2")).toBeNull();
    expect(readSingleSecretPaste("just some words")).toBeNull();
    expect(readSingleSecretPaste("API_KEY=op://vault/item/field")).toBeNull();
  });
});

describe("names and values that look alike", () => {
  it("never turns part of a pasted secret into the name", () => {
    for (const secret of ["QWxhZGRpbjpvcGVuIHNlc2FtZQ==", "abcDEF123=", "P4ss=word", "a1=b2=c3"]) {
      expect(readSingleSecretPaste(secret)).toBeNull();
    }
    expect(readSingleSecretPaste("DATABASE_URL=postgres://u:p@db/app")).toEqual({
      name: "DATABASE_URL",
      value: "postgres://u:p@db/app",
    });
  });

  it("leaves ordinary code alone", () => {
    for (const line of [
      "key = items.map((x) => x.id)",
      "token = self.tokenizer.next()",
      "SORT_KEY=created_at",
      "from hf import hf_hub_download_with_progress_bar",
      '<div class="sk-fading-circle-container-outer">',
      "API_KEY=$OTHER_NAME",
      "API_KEY=${OTHER}",
    ]) {
      expect(found(line), line).toEqual([]);
    }
  });

  it("takes a whole pass phrase and a password that starts with a dollar sign", () => {
    const values = (text: string) => found(text).map((hit) => hit.value);
    expect(values("PASSPHRASE=correct horse battery staple  # old")).toEqual(["correct horse battery staple"]);
    expect(values("PASSWORD=$ecretP4ssword")).toEqual(["$ecretP4ssword"]);
    expect(values("API_TOKEN=abc123def456 and more")).toEqual(["abc123def456"]);
  });
});

describe("names and values that look alike", () => {
  it("never turns a padded secret into its own public name", () => {
    for (const secret of [
      "JBSWY3DPEHPK3PXPJBSWY3DPEE======",
      "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXPJBSW====",
      "HUNTER2=ABC",
      "MY_NAME===",
    ]) {
      expect(readSingleSecretPaste(secret), secret).toBeNull();
    }
    expect(readSingleSecretPaste("TOKEN=abc")).toEqual({ name: "TOKEN", value: "abc" });
  });

  it("finds passwords and keys that hold punctuation", () => {
    for (const [line, value] of [
      ["db_password=Xk9(fT2;qLm8", "Xk9(fT2;qLm8"],
      ["password=Tr0ub4dor;3xyz", "Tr0ub4dor;3xyz"],
      ["apiKey=Zx81kd93jfA7,qq", "Zx81kd93jfA7,qq"],
      ["API_KEY=correct_horse.battery", "correct_horse.battery"],
    ] as const) {
      expect(found(line).map((span) => span.value), line).toEqual([value]);
    }
  });

  it("still leaves code alone", () => {
    for (const line of [
      "api_key = settings.api_key",
      "API_KEY = config.api_key",
      "password = getPassword();",
      "const token = next;",
      "token = (request) => request.id",
    ]) {
      expect(found(line), line).toEqual([]);
    }
  });
});
