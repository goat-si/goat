// Process-wide Pen path signals on the Rust side (mobile Pen L2-E). After a network path change every Rust dialer
// forgets its relay winners and the resolved MagicDNS names go (Go ForgetRelayWinners); after a transport change or a
// return from the background no open Rust relay tunnel takes a new session (Go RetireTunnels). Both are process-wide
// GoatPenRs functions: reading them creates no transport or service and never loads the Go module. A binary without
// them (older than L2-E, or without GoatPenRs) skips them.
import { loadExpo } from "../native/lazyNativeModules";

export interface RustPenPathsNative {
  readonly penForgetPaths?: () => void;
  readonly penRetireTunnels?: () => number;
}

let override: { readonly native: RustPenPathsNative | null } | null = null;

async function pathsNative(): Promise<RustPenPathsNative | null> {
  if (override) return override.native;
  const { requireOptionalNativeModule } = await loadExpo();
  return requireOptionalNativeModule<RustPenPathsNative>("GoatPenRs") ?? null;
}

/** Forgets every Rust relay winner and MagicDNS answer of this process; resolves even when the binary has none. */
export async function forgetRustPenPaths(): Promise<void> {
  try {
    const native = await pathsNative();
    if (typeof native?.penForgetPaths === "function") native.penForgetPaths();
  } catch {
    // A native call that fails changes nothing: the next dial still races every path.
  }
}

/** Retires every Rust relay tunnel of this process; resolves even when the binary has none. */
export async function retireRustPenTunnels(): Promise<void> {
  try {
    const native = await pathsNative();
    if (typeof native?.penRetireTunnels === "function") native.penRetireTunnels();
  } catch {
    // As above: a tunnel that is not retired goes stale after its silence bound and takes no new session then.
  }
}

/** What a network path change reaches, per transport of this launch. */
export interface PenPathForgetters {
  /** Whether this process made a Go dial (only then does Go hold winners and MagicDNS answers). */
  readonly goTransportUsed: () => Promise<boolean>;
  readonly forgetGo: () => Promise<void>;
  /** The Rust direct-hint store when this launch claimed it (its network change also forgets every Rust path). */
  readonly rustHints: { directHintsNetworkChanged(): Promise<void> } | null;
  /** The Rust socket adapter when machine sockets run on Rust (its forget also forgets every Rust path). */
  readonly rustSocketAdapter: () => Promise<{ forgetRelayWinners(): Promise<void> } | null>;
}

/**
 * After a network path change every transport forgets its relay winners and MagicDNS answers: Go where this process
 * dialed with it, and every Rust dialer once, through the hint store, else the Rust socket adapter, else directly (a
 * launch with Rust HTTP alone). A failing call skips that transport only.
 */
export async function forgetPenPathsEverywhere(f: PenPathForgetters): Promise<void> {
  const quiet = (call: () => Promise<unknown>) =>
    Promise.resolve()
      .then(call)
      .then(
        () => undefined,
        () => undefined,
      );
  await Promise.all([
    quiet(async () => {
      if (await f.goTransportUsed()) await f.forgetGo();
    }),
    f.rustHints && quiet(() => f.rustHints!.directHintsNetworkChanged()),
  ]);
  if (f.rustHints) return;
  let adapter: { forgetRelayWinners(): Promise<void> } | null = null;
  try {
    adapter = await f.rustSocketAdapter();
  } catch {
    adapter = null;
  }
  if (adapter !== null) {
    await quiet(() => adapter.forgetRelayWinners());
  } else {
    await forgetRustPenPaths();
  }
}

export function setRustPenPathsNativeForTests(native: RustPenPathsNative | null | undefined): void {
  override = native === undefined ? null : { native };
}
