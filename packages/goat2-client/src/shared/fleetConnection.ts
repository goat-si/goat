/**
 * A machine's connection as Fleet shows it, read from the same presentation as Connections, so
 * SSH failures arrive classified: an unreachable host is `reconnecting` with `unreachable`, and
 * a failure only a person can fix is `error` with the fix in `error`.
 */
export type FleetConnectionState =
  | "connected"
  | "connecting"
  | "reconnecting"
  | "degraded"
  | "unreachable"
  | "offline"
  /** A Boat machine that is not running, so it cannot answer by design. */
  | "stopped"
  | "attention"
  /** Hosts this client has no connection to, such as an SSH host a dispatcher reported. */
  | "unknown";

export interface FleetConnection {
  readonly state: FleetConnectionState;
  /** The state's name, in the words Settings > Connections uses. */
  readonly label: string;
  /** The classified failure, when there is one. */
  readonly reason: string | null;
  /** The step an attempt in progress has reached, such as "Opening connection". */
  readonly step?: string | null;
  /** When this client first saw the connection in this state (epoch ms), for elapsed time. */
  readonly since?: number;
}

export const UNKNOWN_FLEET_CONNECTION: FleetConnection = Object.freeze({
  state: "unknown",
  label: "Status unknown",
  reason: null,
});

