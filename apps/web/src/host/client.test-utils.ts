import { FakeHost } from "./fakeHost.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";

export const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
export const setup = (connect: "open" | "never" = "open", world = demoWorld()) => {
  const fake = new FakeHost(world, { connect, runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { fake, client };
};

