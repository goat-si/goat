import { describe, expect, it } from "vitest";
import type { MachineInterest, MachineRef } from "@goat2/contracts-rs";
import {
  MachineInterestCoordinator,
  machineInterestSinkFromTransport,
  type MachineInterestFrame,
  type OpenMachineOnce,
} from "./machineInterest.ts";

const m42: MachineRef = { nodeId: "remote-42", name: "Worker 042" };

function recorder(policy?: OpenMachineOnce, initialHidden?: boolean) {
  const events: string[] = [];
  const coord = new MachineInterestCoordinator(
    {
      openMachine: (m) => events.push(`open:${m.nodeId}:${m.name}`),
      setMachineInterest: (m, l: MachineInterest) => events.push(`interest:${m.nodeId}:${l}`),
    },
    {
      ...(policy !== undefined ? { openMachineOnce: policy } : {}),
      ...(initialHidden !== undefined ? { initialHidden } : {}),
    },
  );
  return { events, coord };
}

describe("MachineInterestCoordinator, both policies", () => {
  for (const policy of ["per-elevation", "per-connection"] as const) {
    it(`${policy}: folds overlapping holds, deduplicates frames, and handles double-release safely`, () => {
      const { events, coord } = recorder(policy);

      // Hold before connect sends nothing until onOpen().
      const rVisible = coord.hold(m42, "visible");
      expect(events).toEqual([]);

      coord.onOpen();
      expect(events).toEqual(["interest:remote-42:visible"]);

      // Overlapping focus + open elevates and opens once, open before the level.
      const rFocus = coord.hold(m42, "focus", { open: true });
      const rFocus2 = coord.hold(m42, "focus", { open: true });
      expect(events).toEqual(["interest:remote-42:visible", "open:remote-42:Worker 042", "interest:remote-42:focus"]);

      rFocus2();
      rFocus2(); // double release is a no-op
      expect(events).toHaveLength(3);

      // Releasing the last focus hold steps down to visible (without re-opening).
      rFocus();
      expect(events.at(-1)).toBe("interest:remote-42:visible");

      rVisible();
      rVisible();
      expect(events).toEqual([
        "interest:remote-42:visible",
        "open:remote-42:Worker 042",
        "interest:remote-42:focus",
        "interest:remote-42:visible",
        "interest:remote-42:summary",
      ]);
    });

    it(`${policy}: hidden from the start sends nothing; reconnect restores held machines and opens again`, () => {
      const { events, coord } = recorder(policy, true);
      const release = coord.hold(m42, "focus", { open: true });
      coord.onOpen();
      expect(events).toEqual([]);
      coord.setDocumentHidden(false);
      expect(events).toEqual(["open:remote-42:Worker 042", "interest:remote-42:focus"]);

      // A dropped socket sends nothing; the next connection opens and elevates again.
      coord.onClosed();
      coord.setDocumentHidden(true);
      coord.setDocumentHidden(false);
      expect(events).toHaveLength(2);
      coord.onOpen();
      expect(events.slice(2)).toEqual(["open:remote-42:Worker 042", "interest:remote-42:focus"]);

      release();
      expect(events.at(-1)).toBe("interest:remote-42:summary");
    });

    it(`${policy}: a hold on an updated MachineRef sends the newest name`, () => {
      const { events, coord } = recorder(policy);
      coord.onOpen();
      const first = coord.hold(m42, "visible");
      const renamed = coord.hold({ nodeId: "remote-42", name: "Renamed" }, "focus", { open: true });
      expect(events).toEqual(["interest:remote-42:visible", "open:remote-42:Renamed", "interest:remote-42:focus"]);
      renamed();
      first();
    });
  }
});

describe("MachineInterestCoordinator, where the policies differ", () => {
  it("per-elevation (the default, Web/Desktop) opens again after the document was hidden", () => {
    const { events, coord } = recorder();
    coord.onOpen();
    coord.hold(m42, "focus", { open: true });
    coord.setDocumentHidden(true);
    coord.setDocumentHidden(false);
    expect(events).toEqual([
      "open:remote-42:Worker 042",
      "interest:remote-42:focus",
      "interest:remote-42:summary",
      "open:remote-42:Worker 042",
      "interest:remote-42:focus",
    ]);
  });

  it("per-connection (phone) restores the level after hiding without a second open", () => {
    const { events, coord } = recorder("per-connection");
    coord.onOpen();
    coord.hold(m42, "focus", { open: true });
    coord.setDocumentHidden(true);
    coord.setDocumentHidden(false);
    expect(events).toEqual([
      "open:remote-42:Worker 042",
      "interest:remote-42:focus",
      "interest:remote-42:summary",
      "interest:remote-42:focus",
    ]);
  });

  it("per-elevation opens again when a machine is held after its last hold was released", () => {
    const { events, coord } = recorder("per-elevation");
    coord.onOpen();
    coord.hold(m42, "focus", { open: true })();
    coord.hold(m42, "focus", { open: true });
    expect(events).toEqual([
      "open:remote-42:Worker 042",
      "interest:remote-42:focus",
      "interest:remote-42:summary",
      "open:remote-42:Worker 042",
      "interest:remote-42:focus",
    ]);
  });

  it("per-connection keeps a released machine opened for the rest of the connection, and only that connection", () => {
    const { events, coord } = recorder("per-connection");
    coord.onOpen();
    coord.hold(m42, "focus", { open: true })();
    coord.hold(m42, "focus", { open: true })();
    expect(events).toEqual([
      "open:remote-42:Worker 042",
      "interest:remote-42:focus",
      "interest:remote-42:summary",
      "interest:remote-42:focus",
      "interest:remote-42:summary",
    ]);
    coord.onClosed();
    coord.onOpen();
    coord.hold(m42, "focus", { open: true });
    expect(events.slice(5)).toEqual(["open:remote-42:Worker 042", "interest:remote-42:focus"]);
  });

  it("per-elevation: a visible hold never opens the machine, across hide and release", () => {
    const { events, coord } = recorder("per-elevation");
    coord.onOpen();
    const release = coord.hold(m42, "visible");
    coord.setDocumentHidden(true);
    coord.setDocumentHidden(false);
    release();
    expect(events).toEqual([
      "interest:remote-42:visible",
      "interest:remote-42:summary",
      "interest:remote-42:visible",
      "interest:remote-42:summary",
    ]);
  });
});

describe("machineInterestSinkFromTransport", () => {
  it("sends each decision as its host frame, open before level", () => {
    const sent: MachineInterestFrame[] = [];
    const coord = new MachineInterestCoordinator(machineInterestSinkFromTransport({ send: (frame) => sent.push(frame) }));
    coord.onOpen();
    const release = coord.hold(m42, "focus", { open: true });
    release();
    expect(sent).toEqual([
      { type: "open_machine", machine: m42 },
      { type: "set_machine_interest", machine: m42, level: "focus" },
      { type: "set_machine_interest", machine: m42, level: "summary" },
    ]);
  });
});
