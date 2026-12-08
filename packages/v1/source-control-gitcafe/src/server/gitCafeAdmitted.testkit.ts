import * as Layer from "effect/Layer";
import { HostRequestContext } from "../../../source-control-core/src/server/HostRequestContext.ts";

/**
 * GOAT 2 (forge helper adaptation, scripts/v1-lift.d/forge_helper.txt): GitCafeCredentials reads only the credential
 * the helper admitted for the request fiber; it never reads CAFE_TOKEN, saved settings or the cafe CLI. Tests written
 * for GOAT 1 name their account with CAFE_TOKEN and CAFE_HOST; this layer binds the credential the helper admits for it.
 */
export const admittedFromEnv = (env: Readonly<Record<string, string | undefined>>) => {
  const token = env["CAFE_TOKEN"]?.trim();
  const configured = env["CAFE_HOST"]?.trim();
  const origin = URL.parse(
    configured ? (configured.includes("://") ? configured : `https://${configured}`) : "https://git.cafe",
  )?.origin;
  return Layer.succeed(
    HostRequestContext,
    token && origin ? { credential: { provider: "gitcafe", origin, value: token } } : {},
  );
};
