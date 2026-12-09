// Shared setup for the OpenCode 1.x admission tests (opencode-admission.test.ts, opencode-admission-lifecycle.test.ts):
// points the engine at the fake SDK and holds the initialize params and turn settings both files start sessions with.
import { fileURLToPath } from "node:url";
import type { InitializeParams, TurnSettings } from "../src/protocol.ts";

process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = fileURLToPath(new URL("./fakes/opencode-sdk.ts", import.meta.url));
export const modelSelection = { instanceId: "opencode", model: "test/model" };
export const settings: TurnSettings = { modelSelection, runtimeMode: "full-access" };
export const params: InitializeParams = { protocol: 1, engine: "opencode", threadId: "admission-test", cwd: process.cwd(), resume: null, modelSelection, runtimeMode: "full-access", mcp: null, instructions: null, launch: null };
