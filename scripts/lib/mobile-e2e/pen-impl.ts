// Coordinator item C-1 (Pen Rust Phase 4a-2): which Pen implementation the paired mobile E2E's scratch host runs, and
// the checks that the node which minted the pairing invite is that one (scripts/mobile-paired-e2e.ts --pen go|rust).
import * as net from "node:net";

export type PenImplName = "go" | "rust";

/**
 * Why the scratch host's Pen is not the implementation the run asked for, or undefined when it is: the node's own
 * `status` (a Rust daemon answers with "impl":"rust", Go with no impl) and the host's `host_status.penImpl` (active,
 * and no `blocked`: Rust runs, CONTRACT Phase 4a-2).
 */
export function penImplProblem(want: PenImplName, nodeStatus: Record<string, unknown>, hostPenImpl: unknown): string | undefined {
  const nodeImpl = nodeStatus["impl"];
  if (want === "rust" && nodeImpl !== "rust") return "the scratch Pen node's status says impl " + JSON.stringify(nodeImpl ?? null) + ", not rust";
  if (want === "go" && nodeImpl !== undefined) return "the scratch Pen node's status says impl " + JSON.stringify(nodeImpl) + ", not Go";
  const host = (hostPenImpl ?? {}) as { active?: unknown; blocked?: unknown };
  if (want === "rust" && host.active !== "rust") return "host_status.penImpl.active is " + JSON.stringify(host.active ?? null) + ", not rust";
  if (want === "rust" && host.blocked !== undefined) return "host_status.penImpl.blocked is " + JSON.stringify(host.blocked);
  if (want === "go" && host.active !== undefined && host.active !== "go") return "host_status.penImpl.active is " + JSON.stringify(host.active) + ", not go";
  return undefined;
}

/** One `{"op":"status"}` on the Pen node's control socket: read-only, answered to any client by Go and Rust alike. */
export function controlStatus(socket: string, timeoutMs = 5000): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const c = net.createConnection(socket);
    let data = "";
    const timer = setTimeout(() => { c.destroy(); reject(new Error("no status from " + socket + " within " + timeoutMs + " ms")); }, timeoutMs);
    const done = (f: () => void) => { clearTimeout(timer); c.destroy(); f(); };
    c.setEncoding("utf8");
    c.once("connect", () => c.write('{"op":"status"}\n'));
    c.on("data", (chunk: string) => {
      data += chunk;
      const nl = data.indexOf("\n");
      if (nl < 0) return;
      try {
        const reply = JSON.parse(data.slice(0, nl)) as Record<string, unknown>;
        done(() => resolve(reply));
      } catch (e) {
        done(() => reject(e as Error));
      }
    });
    c.once("error", (e) => done(() => reject(e)));
  });
}
