import { describe, expect, it } from "vitest";
import { findSecretSpans } from "../src/textSpans.ts";

describe("findSecretSpans (@goat2/secret-redaction/text)", () => {
  it("finds high-confidence tokens inside .env, JSON, CLI flags, query params, and Authorization headers", () => {
    const ruleIds = [
      "openai-style-key",
      "github-token",
      "google-api-key",
      "aws-access-key",
      "bearer-auth",
    ];
    const openaiKey = "sk-proj-1234567890abcdef12345678";
    const ghToken = "ghp_1234567890abcdefghij1234567890";
    const googleKey = "AIzaSyD1234567890abcdef1234567890abcdef1";
    const awsKey = "AKIAIOSFODNN7EXAMPLE";

    const envSample = `OPENAI_API_KEY=${openaiKey}\n{"api_key":"${openaiKey}"}\n--token ${ghToken}\n?api_key=${googleKey}\nAuthorization: Bearer ${ghToken}\naws=${awsKey}`;
    const spans = findSecretSpans(envSample, { ruleIds });

    const matched = spans.map((span) => ({
      ruleId: span.ruleId,
      value: envSample.slice(span.start, span.end),
    }));
    expect(matched).toEqual([
      { ruleId: "openai-style-key", value: openaiKey },
      { ruleId: "openai-style-key", value: openaiKey },
      { ruleId: "github-token", value: ghToken },
      { ruleId: "google-api-key", value: googleKey },
      { ruleId: "github-token", value: ghToken },
      { ruleId: "aws-access-key", value: awsKey },
    ]);
  });

  it("trims leading whitespace from bearer-auth spans so the space after Bearer stays intact", () => {
    const token = "opaque_bearer_token_value_9876543210";
    const text = `Authorization: Bearer   ${token}`;
    const spans = findSecretSpans(text, { ruleIds: ["bearer-auth"] });
    expect(spans).toHaveLength(1);
    const span = spans[0];
    expect(span?.ruleId).toBe("bearer-auth");
    expect(text.slice(span!.start, span!.end)).toBe(token);
  });

  it("respects PEM boundaries so inner base64 chunks are not fragmented", () => {
    const pem = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ==\n-----END PRIVATE KEY-----";
    const spans = findSecretSpans(`key:\n${pem}\ndone`, {
      ruleIds: ["pem-private-key-block", "pem-private-key-header", "openai-style-key"],
    });
    expect(spans).toHaveLength(1);
    expect(spans[0]?.ruleId).toBe("pem-private-key-block");
  });
});
