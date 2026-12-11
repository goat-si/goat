import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: unknown) => spec,
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));

import * as client from "./artifactsClient";

describe("artifact mutation commands", () => {
  it("sends the exact input and returns each host result", async () => {
    const detail = { artifact: { artifactId: "a" }, versions: [] };
    const write = { artifact: { artifactId: "a" }, version: { version: 3 }, replayed: false };
    const deleted = { artifact: { artifactId: "a" }, replayed: false };
    const cases = [
      ["deleteArtifactCommand", "goat2.artifactDelete", { artifactId: "a", expectedVersion: 2 }, deleted],
      ["renameArtifactCommand", "goat2.artifactRename", { artifactId: "a", title: "B" }, detail],
      ["restoreArtifactCommand", "goat2.artifactRestore", { artifactId: "a", version: 1, expectedVersion: 2 }, write],
      ["updateArtifactCommand", "goat2.artifactUpdate", { artifactId: "a", expectedVersion: 2, text: "new" }, write],
      ["setArtifactStarredCommand", "goat2.artifactSetStarred", { artifactId: "a", starred: true }, detail],
    ] as const;
    for (const [name, method, input, value] of cases) {
      const send = vi.fn(() => Effect.succeed(value));
      const session = await Effect.runPromise(SubscriptionRef.make(Option.some({ client: { [method]: send } })));
      const supervisor = { session } as unknown as EnvironmentSupervisor.EnvironmentSupervisor["Service"];
      const command = (client as unknown as Record<string, { execute: (arg: unknown) => Effect.Effect<unknown, unknown, EnvironmentSupervisor.EnvironmentSupervisor> }>)[name]!;
      const result = await Effect.runPromise(command.execute(input).pipe(Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor)));
      expect(send).toHaveBeenCalledWith(input);
      expect(result).toEqual(value);
    }
  });
});
