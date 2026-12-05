// P6-K: Settings > Shortcuts saves to this machine's host (`<dataDir>/keybindings.json`, goat2-host
// keybindings_get / keybindings_save) when host_status.keybindings says the host keeps them, and every window
// applies the host's keybindings_updated push. Without it (an older host, or no connection) rules stay in this
// browser profile's storage as before. GOAT 1 kept the file on its server too (apps/server/src/config.ts:163 @
// 916b5ccc1b2) and pushed keybindingsUpdated to every client (packages/contracts/src/server.ts:657-707).
import type { KeybindingEntry } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import {
  applyHostKeybindingsPush,
  attachHostKeybindingsBridge,
  createHostKeybindingsBridge,
  getCustomKeybindingRules,
  getKeybindingsChangeCount,
  isKeybindingsHostMoved,
  markKeybindingsHostMoved,
  type KeybindingsHostClientLike,
} from "./keybindingsStore.ts";

type KeybindingsHost = Pick<
  HostClient,
  "getKeybindings" | "saveKeybindings" | "getSnapshot" | "watchKeybindingsCapability" | "watchKeybindingsUpdated"
>;

/** Attaches the host keybindings bridge while the host keeps keybindings; returns the teardown. */
export function connectKeybindingsHost(client: KeybindingsHost): () => void {
  // Test doubles and embeds without these methods keep the browser-storage behavior.
  if (typeof client.watchKeybindingsCapability !== "function" || typeof client.watchKeybindingsUpdated !== "function") {
    return () => {};
  }
  const bridgeClient: KeybindingsHostClientLike = {
    command: (body) =>
      body["type"] === "keybindings_save"
        ? client.saveKeybindings(body["rules"] as ReadonlyArray<KeybindingEntry>)
        : client.getKeybindings(),
    getSnapshot: () => ({ connection: client.getSnapshot().connection }),
  };
  let detach: (() => void) | null = null;
  let wanted = false;
  let attempt = 0;
  // While no bridge is attached, edits go to this profile only. The change count when that began tells the
  // next attach whether to send this profile's rules (edited meanwhile) or read the host's.
  let detachedSince = getKeybindingsChangeCount();
  const attach = async () => {
    const mine = ++attempt;
    if (!isKeybindingsHostMoved()) {
      // Shortcuts this profile kept before the host did move into the host file once, and only into a host
      // that has no file yet: a file someone already saved (even with none) is never overwritten.
      const local: KeybindingEntry[] = getCustomKeybindingRules().map((rule) =>
        rule.when === undefined
          ? { command: rule.command, key: rule.key }
          : { command: rule.command, key: rule.key, when: rule.when },
      );
      if (local.length > 0) {
        const moved = await client.saveKeybindings(local, { ifAbsent: true });
        if (mine !== attempt || !wanted) return;
        // Not answered: keep this profile's rules and try again on the next connection.
        if (!moved.ok) return;
      }
      markKeybindingsHostMoved();
    }
    if (mine !== attempt || !wanted) return;
    const editedWhileDetached = getKeybindingsChangeCount() !== detachedSince;
    detach = attachHostKeybindingsBridge(createHostKeybindingsBridge(bridgeClient), {
      sendLocal: editedWhileDetached,
    });
  };
  // host_status repeats on every pressure or admission change: attach only when the capability turns on, so a
  // repeat neither re-reads the file nor resets the bookkeeping of a save in flight. A dropped connection
  // turns it off, so a reconnect reads the file again.
  const stopCapability = client.watchKeybindingsCapability((enabled) => {
    if (enabled === true) {
      if (wanted) return;
      wanted = true;
      void attach();
    } else if (wanted) {
      wanted = false;
      attempt += 1;
      if (detach !== null) detachedSince = getKeybindingsChangeCount();
      detach?.();
      detach = null;
    }
  });
  const stopPush = client.watchKeybindingsUpdated((rules) => applyHostKeybindingsPush(rules));
  return () => {
    stopPush();
    stopCapability();
    wanted = false;
    attempt += 1;
    detach?.();
    detach = null;
  };
}

