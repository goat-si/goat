import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { ForwardCompatibleOptional, TrimmedNonEmptyString } from "./baseSchemas.ts";
import {
  ExecutionEnvironmentCapabilities,
  ExecutionEnvironmentDescriptor,
  ORCHESTRATION_PROTOCOL_HEADER,
  ORCHESTRATION_PROTOCOL_VERSION,
  ORCHESTRATION_PROTOCOL_VERSION_TEXT,
  supportsMemoryProtocol,
} from "./environment.ts";
import { EnvironmentHttpApi } from "./environmentHttp.ts";

const decodeDescriptor = Schema.decodeUnknownSync(ExecutionEnvironmentDescriptor);
const decodeOlderCapabilities = Schema.decodeUnknownSync(
  Schema.Struct({
    serverInstallation: ForwardCompatibleOptional(
      Schema.Union([
        Schema.Struct({ kind: Schema.Literals(["npx", "pnpm-dlx", "bunx"]) }),
        Schema.Struct({ kind: Schema.Literal("npm-global"), prefix: TrimmedNonEmptyString }),
      ]),
    ),
  }),
);

const descriptor = {
  environmentId: "environment-1",
  label: "Local",
  platform: { os: "darwin", arch: "arm64" },
  serverVersion: "0.0.32",
  capabilities: { repositoryIdentity: true },
} as const;

describe("environment protocol and forward compatibility", () => {
  it("rejects upstream header 2 on every authenticated orchestration HTTP endpoint", () => {
    expect(ORCHESTRATION_PROTOCOL_VERSION_TEXT).toBe(String(ORCHESTRATION_PROTOCOL_VERSION));
    for (const endpoint of Object.values(EnvironmentHttpApi.groups.orchestration.endpoints)) {
      const headers = endpoint.headers;
      expect(headers).toBeDefined();
      if (headers === undefined) throw new Error("Missing protocol headers");
      const acceptsHeaders = Schema.is(headers);
      expect(acceptsHeaders({ [ORCHESTRATION_PROTOCOL_HEADER]: "2" })).toBe(false);
      expect(
        acceptsHeaders({ [ORCHESTRATION_PROTOCOL_HEADER]: ORCHESTRATION_PROTOCOL_VERSION_TEXT }),
      ).toBe(true);
    }
  });

  it("enables only memory protocol v1 and disables absent or future versions", () => {
    expect(supportsMemoryProtocol(decodeDescriptor(descriptor).capabilities)).toBe(false);
    for (const protocolVersion of [0, 1, 2]) {
      const c = decodeDescriptor({
        ...descriptor,
        capabilities: { memory: { protocolVersion } },
      }).capabilities;
      expect(supportsMemoryProtocol(c)).toBe(protocolVersion === 1);
    }
  });

  it("keeps serverInstallation and linkedThreadRefreshes compatible across older and newer peers", () => {
    const installation = {
      kind: "goat-launcher",
      launcher: "/home/sam/.local/bin/goat",
      baseDir: "/home/sam/.goat",
    };
    const withInstallation = {
      ...descriptor,
      capabilities: { ...descriptor.capabilities, serverInstallation: installation },
    };
    expect(decodeDescriptor(withInstallation).capabilities.serverInstallation).toEqual(
      installation,
    );
    expect(decodeOlderCapabilities(withInstallation.capabilities)).toEqual({});
    for (const bad of [{ kind: "future-manager" }, { kind: "npm-global" }, { ...installation, launcher: "" }]) {
      expect(
        decodeDescriptor({ ...descriptor, capabilities: { serverInstallation: bad } }).capabilities
          .serverInstallation,
      ).toBeUndefined();
    }

    const decodeCapabilities = Schema.decodeUnknownSync(ExecutionEnvironmentCapabilities);
    const { linkedThreadRefreshes: _addedField, ...fieldsBeforeRefreshes } =
      ExecutionEnvironmentCapabilities.fields;
    const decodeBeforeRefreshes = Schema.decodeUnknownSync(Schema.Struct(fieldsBeforeRefreshes));
    expect(
      Object.hasOwn(
        decodeBeforeRefreshes({ repositoryIdentity: true, linkedThreadRefreshes: true }),
        "linkedThreadRefreshes",
      ),
    ).toBe(false);
    expect(() => decodeCapabilities({ linkedThreadRefreshes: "yes" })).toThrow();
  });
});
