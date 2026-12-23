// Which host this page really talks to, worked out from the page's own connection. A host can report any name and any
// route, so nothing here comes from what the host sends.
import { isElectronRenderer } from "../electronEnv.ts";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { getHostedAuthSnapshot, useHostedAuthStore, type HostedAuthSnapshot } from "../hosted/hostedAuth.ts";
import { isHostedBrowserOrigin } from "../hosted/hostedRuntime.ts";

export interface ConnectedHost {
  /** The host runs on the device that shows this page. */
  readonly onThisDevice: boolean;
  /** Its name in the signed-in account, or the address the page connects to. Null when it is on this device. */
  readonly name: string | null;
}

const THIS_DEVICE: ConnectedHost = { onThisDevice: true, name: null };
const LOOPBACK: ReadonlySet<string> = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** The hosted app is a website, and the host behind it is the machine picked in the account. */
function hostedHostName({ session, activeNodeId }: HostedAuthSnapshot): string {
  const host = session?.hosts.find((item) => item.nodeId === activeNodeId) ?? session?.hosts[0];
  return host?.name.trim() || host?.nodeId || window.location.host;
}

function connectedHost(auth: HostedAuthSnapshot): ConnectedHost {
  if (isElectronRenderer()) return THIS_DEVICE;
  // ?host= can point a page from this device at a host somewhere else.
  const base = hostHttpBase();
  if (base === null && isHostedBrowserOrigin()) return { onThisDevice: false, name: hostedHostName(auth) };
  const { hostname, host } = base === null ? window.location : new URL(base);
  return LOOPBACK.has(hostname) ? THIS_DEVICE : { onThisDevice: false, name: host };
}

export function readConnectedHost(): ConnectedHost {
  return connectedHost(getHostedAuthSnapshot());
}

export function useConnectedHostName(): string | null {
  return useHostedAuthStore((auth) => connectedHost(auth).name);
}
