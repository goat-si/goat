// Settings > General > Open at login (Discussion #2667): starts the packaged GOAT desktop app automatically when
// signing in on Windows or macOS. Hidden in web browsers, Linux, and unpackaged dev runs; re-reads when the window
// regains focus so changes made in Windows Startup Apps or macOS Login Items appear immediately.
import { useSyncExternalStore } from "react";
import { useWebT } from "./i18n/index.ts";
import { SettingsRow } from "./components/settings/settingsLayout";
import { Switch } from "./components/ui/switch";
import {
  loginItemStatusKey,
  parseDesktopLoginItemState,
  type DesktopLoginItemState,
} from "./openAtLogin.ts";

type LoginItemRead = "checking" | DesktopLoginItemState;

interface LoginItemStoreSnapshot {
  readonly read: LoginItemRead;
  readonly saving: boolean;
}

function desktopBridge() {
  const bridge = typeof window === "undefined" ? undefined : window.goat2Desktop;
  return bridge?.getLoginItemState && bridge.setLoginItemEnabled ? bridge : null;
}

const INITIAL_SNAPSHOT: LoginItemStoreSnapshot = { read: "checking", saving: false };

// One shared store across mounted rows: keeps the last resolved state on revisit (no unmount flash or dropped
// `#open-at-login` focus) while reconciling in the background, and synchronizes `saving` across every subscriber.
let store: LoginItemStoreSnapshot = INITIAL_SNAPSHOT;
let lastBridge: ReturnType<typeof desktopBridge> = null;
let generation = 0;
const listeners = new Set<() => void>();

function notify() {
  for (const listener of listeners) listener();
}

function setStore(next: LoginItemStoreSnapshot) {
  store = next;
  notify();
}

function refresh() {
  if (store.saving) return;
  const bridge = desktopBridge();
  const get = bridge?.getLoginItemState;
  if (!get) return;
  const asked = ++generation;
  void get().then(
    (raw) => {
      if (asked !== generation || bridge !== lastBridge) return;
      const parsed = parseDesktopLoginItemState(raw);
      if (parsed) {
        setStore({ read: parsed, saving: store.saving });
      } else if (typeof store.read !== "string" && store.read.supported) {
        setStore({ read: { ...store.read, ok: false, errorCode: "read_failed" }, saving: store.saving });
      }
    },
    () => {
      if (asked !== generation || bridge !== lastBridge) return;
      if (typeof store.read !== "string" && store.read.supported) {
        setStore({ read: { ...store.read, ok: false, errorCode: "read_failed" }, saving: store.saving });
      }
    },
  );
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    const bridge = desktopBridge();
    if (bridge !== lastBridge) {
      lastBridge = bridge;
      generation++;
      store = INITIAL_SNAPSHOT;
    }
    window.addEventListener("focus", refresh);
    refresh();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      window.removeEventListener("focus", refresh);
      if (!store.saving) generation++;
    }
  };
}

function applyLoginItemEnabled(checked: boolean, previous: DesktopLoginItemState): void {
  const bridge = desktopBridge();
  const set = bridge?.setLoginItemEnabled;
  if (!set || store.saving) return;
  const asked = ++generation;
  setStore({ read: previous, saving: true });
  void set(checked).then(
    (raw) => {
      if (asked !== generation || bridge !== lastBridge) return;
      const parsed = parseDesktopLoginItemState(raw);
      if (parsed) {
        // When both write and fallback read failed, keep the prior switch position instead of jumping to OFF.
        const nextRead =
          !parsed.ok && parsed.systemState === null
            ? { ...parsed, enabled: previous.enabled }
            : parsed;
        setStore({ read: nextRead, saving: false });
      } else {
        setStore({ read: { ...previous, ok: false, errorCode: "write_failed" }, saving: false });
      }
    },
    () => {
      if (asked !== generation || bridge !== lastBridge) return;
      setStore({ read: { ...previous, ok: false, errorCode: "write_failed" }, saving: false });
    },
  );
}

const snapshot = (): LoginItemStoreSnapshot => store;
const serverSnapshot = (): LoginItemStoreSnapshot => INITIAL_SNAPSHOT;

export function OpenAtLoginRow() {
  if (!desktopBridge()) return null;
  return <OpenAtLoginRowBody />;
}

function OpenAtLoginRowBody() {
  const webT = useWebT();
  const { read, saving } = useSyncExternalStore(subscribe, snapshot, serverSnapshot);

  if (read === "checking" || !read.supported) return null;

  const statusKey = loginItemStatusKey(read);
  const canToggle = !saving && !(read.ok === false && read.systemState === null);

  return (
    <SettingsRow
      id="open-at-login"
      title={webT("settings.general.openAtLogin.title")}
      description={webT("settings.general.openAtLogin.description")}
      status={statusKey ? webT(statusKey) : null}
      control={
        <Switch
          aria-label={webT("settings.general.openAtLogin.title")}
          checked={read.enabled}
          disabled={!canToggle}
          onCheckedChange={(checked) => applyLoginItemEnabled(Boolean(checked), read)}
        />
      }
    />
  );
}
