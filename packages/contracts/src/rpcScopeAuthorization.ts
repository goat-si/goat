import * as RpcMiddleware from "effect/rpc/RpcMiddleware";
import { EnvironmentAuthorizationError } from "./auth.ts";

export class RpcScopeAuthorization extends RpcMiddleware.Service<RpcScopeAuthorization>()(
  "goat/contracts/RpcScopeAuthorization",
  { error: EnvironmentAuthorizationError },
) {}
