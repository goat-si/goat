// "Use reset" from the button's command to the frame, over the app's provider port and a host.
import { ProviderInstanceId, type EnvironmentId, type ProviderConsumeResetCreditInput } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import { afterEach, expect, it, vi } from "vitest";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { FakeProviders, demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import { runAtomCommand } from "../lib/atomCommands.ts";
import { installProviderPort } from "../providerPort.ts";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { serverEnvironment } from "./server";

const AT = "2026-11-29T00:00:00.000Z";
const codex = ProviderInstanceId.make("codex");
const accountKey = "acct1_0123456789abcdef0123456789abcdef";

async function setup(machine: MachineRef | null = null) {
  const providers = new FakeProviders(demoProviderEntries(AT), undefined, { now: () => AT });
  providers.setUsage("codex", { providerInstanceId: "codex", checkedAt: AT, accountKey, resetCredits: { availableCount: 1, nextCreditId: "credit-1" },
    windows: [{ id: "primary", kind: "session", label: "Session", usedPercent: 100 }] });
  const fake = new FakeHost({ ...demoWorld(), providers }, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const command = vi.spyOn(client, "command");
  installProviderPort(hostProviderPort(client, machine) as unknown as Parameters<typeof installProviderPort>[0]);
  await vi.waitFor(() => { expect(client.getSnapshot().connection).toBe("open"); });
  const redeem = async (input: ProviderConsumeResetCreditInput & { accountKey?: string }, environmentId: EnvironmentId = GOAT2_ENVIRONMENT_ID) => {
    const result = await runAtomCommand(appAtomRegistry, serverEnvironment.consumeResetCredit, { environmentId, input }, { reportFailure: false, reportDefect: false });
    return result._tag === "Success" ? result.value.outcome : Cause.squash(result.cause) as Error;
  };
  return { command, providers, redeem, sent: () => fake.received.filter((f) => f.type === "provider_consume_reset_credit") };
}

afterEach(() => { installProviderPort(null); });

it("uses the named reset once and answers with what the host did", async () => {
  const { command, providers, redeem, sent } = await setup();
  expect(await redeem({ instanceId: codex, accountKey, creditId: "credit-1" })).toBe("reset");
  expect(sent()).toEqual([expect.objectContaining({ instanceId: "codex", accountKey, creditId: "credit-1" })]);
  // Longer than the host's own two steps, so the window hears how it ended.
  expect(command).toHaveBeenCalledWith(expect.anything(), expect.any(String), { timeoutMs: 75_000 });
  expect(providers.entries.find((e) => e.instanceId === "codex")?.usage?.windows[0]?.usedPercent).toBe(0);
  expect(await redeem({ instanceId: codex, accountKey })).toBe("noCredit");
  expect(sent().at(-1)).not.toHaveProperty("creditId");
});

it("passes the host's refusal on, and an answer without an outcome is no success", async () => {
  const { command, redeem } = await setup();
  command.mockResolvedValueOnce({ ok: false, error: { code: "failed_precondition", reason: "not_allowed", message: "Signed in to another account.", retryable: false } } as never);
  expect(await redeem({ instanceId: codex, accountKey })).toMatchObject({ message: "Signed in to another account." });
  command.mockResolvedValueOnce({ ok: true, value: {} } as never);
  expect(await redeem({ instanceId: codex, accountKey })).toBeInstanceOf(Error);
});

it("uses no reset of another account than the confirmed one", async () => {
  const { providers, redeem } = await setup();
  expect(await redeem({ instanceId: codex, accountKey: "acct1_fedcba9876543210fedcba9876543210" })).toBeInstanceOf(Error);
  expect(providers.entries.find((e) => e.instanceId === "codex")?.usage?.windows[0]?.usedPercent).toBe(100);
});

it("sends nothing for a hub's account, an account nobody named, another environment or another machine", async () => {
  const local = await setup();
  const hub = { sourceId: "s", accountId: "a", creditId: "c" } as ProviderConsumeResetCreditInput;
  expect(await local.redeem(hub)).toBeInstanceOf(Error);
  expect(await local.redeem({ instanceId: codex, accountKey }, "elsewhere" as EnvironmentId)).toBeInstanceOf(Error);
  expect(await local.redeem({ instanceId: codex })).toBeInstanceOf(Error);
  expect(local.sent()).toEqual([]);
  const remote = await setup({ nodeId: "n2", name: "Studio" });
  expect(await remote.redeem({ instanceId: codex, accountKey })).toBeInstanceOf(Error);
  expect(remote.sent()).toEqual([]);
});
