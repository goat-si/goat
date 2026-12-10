import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import {
  AuthTokenExchangeRequest,
  AuthTokenExchangeGrantType,
  AuthAccessTokenType,
} from "./auth.ts";
import { EnvironmentHttpApi } from "./environmentHttp.ts";
import { ORCHESTRATION_PROTOCOL_VERSION_TEXT } from "./environment.ts";

const decodeTokenRequest = Schema.decodeSync(AuthTokenExchangeRequest);

// goat-rename: legacy-begin
it.each([
  "urn:t3:params:oauth:token-type:environment-bootstrap",
  "urn:goat:params:oauth:token-type:environment-bootstrap",
] as const)("accepts bootstrap token type %s", (subject_token_type) => {
  expect(
    decodeTokenRequest({
      grant_type: AuthTokenExchangeGrantType,
      subject_token: "credential",
      subject_token_type,
      requested_token_type: AuthAccessTokenType,
    }).subject_token_type,
  ).toBe(subject_token_type);
});
// HttpApiEndpoint erases header codec types; this schema has no decoding/encoding services.
const headersSchema = EnvironmentHttpApi.groups.orchestration.endpoints.shellSnapshot
  .headers! as Schema.Codec<unknown>;
const decodeHeaders = Schema.decodeUnknownSync(headersSchema);
const encodeHeaders = Schema.encodeUnknownSync(headersSchema);
describe("orchestration protocol header aliases", () => {
  it.each(["x-t3-orchestration-protocol", "x-goat-orchestration-protocol"])(
    "accepts %s and encodes GOAT headers",
    (header) => {
      const decoded = decodeHeaders({
        [header]: ORCHESTRATION_PROTOCOL_VERSION_TEXT,
      });
      expect(decoded).toEqual({
        "x-goat-orchestration-protocol": ORCHESTRATION_PROTOCOL_VERSION_TEXT,
      });
      expect(encodeHeaders(decoded)).toEqual(decoded);
    },
  );
  it("rejects missing or incompatible protocol versions without downgrade", () => {
    for (const value of [
      {},
      { "x-goat-orchestration-protocol": "wrong" },
      {
        "x-goat-orchestration-protocol": "wrong",
        "x-t3-orchestration-protocol": ORCHESTRATION_PROTOCOL_VERSION_TEXT,
      },
    ]) {
      expect(() => decodeHeaders(value)).toThrow();
    }
  });
});
// goat-rename: legacy-end
