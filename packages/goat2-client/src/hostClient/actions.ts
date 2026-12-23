// Frozen static action object for HostClientCore (H-21): separates stable imperative command/dispatch methods from
// reactive HostSnapshot state so action-only UI components never subscribe to high-frequency streaming updates.
import type { HostClientFrames } from "./frames.ts";

export interface HostClientActions {
  readonly sendMessage: HostClientFrames["sendMessage"];
  readonly resend: HostClientFrames["resend"];
  readonly discard: HostClientFrames["discard"];
  readonly adoptOutboxEntries: HostClientFrames["adoptOutboxEntries"];
  readonly command: HostClientFrames["command"];
  readonly watchThread: HostClientFrames["watchThread"];
  readonly retryThreadView: HostClientFrames["retryThreadView"];
  readonly releaseOlderLines: HostClientFrames["releaseOlderLines"];
  readonly readOlder: HostClientFrames["readOlder"];
  readonly expandFoldedTurn: HostClientFrames["expandFoldedTurn"];
  readonly openMachine: HostClientFrames["openMachine"];
  readonly setMachineInterest: HostClientFrames["setMachineInterest"];
  readonly holdMachineInterest: HostClientFrames["holdMachineInterest"];
  readonly setDocumentHidden: HostClientFrames["setDocumentHidden"];
  readonly close: HostClientFrames["close"];
}

export function createHostClientActions(client: HostClientFrames): HostClientActions {
  return Object.freeze({
    sendMessage: (...args: Parameters<HostClientFrames["sendMessage"]>) => client.sendMessage(...args),
    resend: (...args: Parameters<HostClientFrames["resend"]>) => client.resend(...args),
    discard: (...args: Parameters<HostClientFrames["discard"]>) => client.discard(...args),
    adoptOutboxEntries: (...args: Parameters<HostClientFrames["adoptOutboxEntries"]>) => client.adoptOutboxEntries(...args),
    command: (<T extends Parameters<HostClientFrames["command"]>[0]>(
      body: T,
      clientRequestId?: string,
      options?: Parameters<HostClientFrames["command"]>[2],
    ) => client.command(body, clientRequestId, options)) as HostClientFrames["command"],
    watchThread: (...args: Parameters<HostClientFrames["watchThread"]>) => client.watchThread(...args),
    retryThreadView: (...args: Parameters<HostClientFrames["retryThreadView"]>) => client.retryThreadView(...args),
    releaseOlderLines: (...args: Parameters<HostClientFrames["releaseOlderLines"]>) => client.releaseOlderLines(...args),
    readOlder: (...args: Parameters<HostClientFrames["readOlder"]>) => client.readOlder(...args),
    expandFoldedTurn: (...args: Parameters<HostClientFrames["expandFoldedTurn"]>) => client.expandFoldedTurn(...args),
    openMachine: (...args: Parameters<HostClientFrames["openMachine"]>) => client.openMachine(...args),
    setMachineInterest: (...args: Parameters<HostClientFrames["setMachineInterest"]>) => client.setMachineInterest(...args),
    holdMachineInterest: (...args: Parameters<HostClientFrames["holdMachineInterest"]>) => client.holdMachineInterest(...args),
    setDocumentHidden: (...args: Parameters<HostClientFrames["setDocumentHidden"]>) => client.setDocumentHidden(...args),
    close: () => client.close(),
  });
}
