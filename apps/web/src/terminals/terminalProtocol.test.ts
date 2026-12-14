import { describe, expect, it } from "vitest";
import * as terminalState from "../state/terminal.ts";
import { NO_PROTOCOL_FACTS, protocolAtomFactory, readProtocolFacts } from "./terminalProtocol.ts";

describe("lane T3 protocol facts", () => {
  it("reads programState and leads by their exact field names", () => {
    expect(readProtocolFacts({ programState: { state: "blocked", blockedKind: "question", title: " Approve? ", message: "rm -rf build", progress: 140, revision: 3 }, leads: false })).toEqual({
      programState: { state: "blocked", blockedKind: "question", title: "Approve?", message: "rm -rf build", progress: 100, revision: 3 },
      leads: false,
    });
  });

  it("drops unknown states and kinds and treats absence as no facts", () => {
    expect(readProtocolFacts({ programState: { state: "sleeping" } })).toBe(NO_PROTOCOL_FACTS);
    expect(readProtocolFacts({ programState: { state: "working", blockedKind: "coffee" } })).toEqual({ programState: { state: "working" } });
    expect(readProtocolFacts(null)).toBe(NO_PROTOCOL_FACTS);
    expect(readProtocolFacts({ leads: "yes" })).toBe(NO_PROTOCOL_FACTS);
  });

  it("finds the atom factory only when the terminal state module exports it", () => {
    expect(protocolAtomFactory({})).toBeNull();
    const factory = () => ({});
    expect(protocolAtomFactory({ terminalProtocolAtom: factory })).toBe(factory);
  });

  it("lights up on the landed lane T3 state module (terminalProtocolAtom, #6037)", () => {
    expect(protocolAtomFactory(terminalState)).toBe(terminalState.terminalProtocolAtom);
    // HostClient.terminalSnapshot's shape: { programState?, leads? }, undefined before the first report.
    expect(readProtocolFacts(undefined)).toBe(NO_PROTOCOL_FACTS);
    expect(readProtocolFacts({ leads: false })).toEqual({ leads: false });
  });
});
