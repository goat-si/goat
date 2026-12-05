// @vitest-environment jsdom
// Review P2 on goat2_p10_owner_host: Pen still starting when the app opens answers identity_read without a machine
// name; the shared store reads again until it has one, so first run still appears (the cursor case is never left
// unconfirmed for the session).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { useMachineIdentityFrom, type MachineIdentitySource, type UseMachineIdentity } from "./machineIdentity.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const penStarting: MachineIdentity = { account: "anonymous", tailscale: "running", machines: 0, needsConfirmation: false };
const penUp: MachineIdentity = { ...penStarting, machineName: "cursor", sharedName: "image_hostname", machines: 1, needsConfirmation: true };

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); document.body.innerHTML = ""; });

it("reads again until Pen answers with this machine's name, and stops when nobody listens", async () => {
  const answers = [penStarting, penStarting, penUp];
  let reads = 0;
  let capability: ((enabled: boolean | null) => void) | null = null;
  const source: MachineIdentitySource = {
    watchMachineIdentityCapability: (cb) => { capability = cb; return () => { capability = null; }; },
    identityRead: async () => ({ ok: true, value: answers[Math.min(reads++, answers.length - 1)]! }),
    identitySet: async () => ({ ok: false, message: "unused" }),
  };
  let seen: UseMachineIdentity | null = null;
  function Probe() { seen = useMachineIdentityFrom(source); return null; }
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() => root.render(createElement(Probe)));
  await act(async () => { capability!(true); await Promise.resolve(); });
  expect(reads).toBe(1);
  expect(seen!.state).toMatchObject({ status: "ready", identity: { machines: 0 } });

  await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
  expect(reads).toBe(3);
  expect(seen!.state).toMatchObject({ status: "ready", identity: { machineName: "cursor", needsConfirmation: true } });

  // Once the name is known, no more reads; after unmount, none either.
  await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
  expect(reads).toBe(3);
  act(() => root.unmount());
});

it("stops retrying when the last listener leaves", async () => {
  let reads = 0;
  let capability: ((enabled: boolean | null) => void) | null = null;
  const source: MachineIdentitySource = {
    watchMachineIdentityCapability: (cb) => { capability = cb; return () => { capability = null; }; },
    identityRead: async () => { reads++; return { ok: true, value: penStarting }; },
    identitySet: async () => ({ ok: false, message: "unused" }),
  };
  function Probe() { useMachineIdentityFrom(source); return null; }
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() => root.render(createElement(Probe)));
  await act(async () => { capability!(true); await Promise.resolve(); });
  act(() => root.unmount());
  const after = reads;
  await act(async () => { await vi.advanceTimersByTimeAsync(300_000); });
  expect(reads).toBe(after);
});
