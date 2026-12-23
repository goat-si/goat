// Settings › General: localStorage-backed confirmation toggle for closing side chat tabs.
import { useSyncExternalStore } from "react";
import { V1SettingResetButton, V1SettingsRow, V1SettingsSwitch } from "../../surfaces.settings.ts";
import { useWebT } from "../../i18n/index.ts";

export const SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY = "goat2:side-chat:close-without-asking";

const listeners = new Set<() => void>();

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function readConfirmSideChatClose(): boolean {
  if (typeof window === "undefined") return true;
  try {
    return window.localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY) !== "1";
  } catch {
    return true;
  }
}

export function writeConfirmSideChatClose(confirm: boolean): void {
  if (typeof window !== "undefined") {
    try {
      if (confirm) {
        window.localStorage.removeItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY);
      } else {
        window.localStorage.setItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY, "1");
      }
    } catch {
      // Ignore storage write errors (e.g. private browsing or restricted storage).
    }
  }
  notifyListeners();
}

function subscribeConfirmSideChatClose(listener: () => void): () => void {
  listeners.add(listener);
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY) {
      listener();
    }
  };
  if (typeof window !== "undefined") {
    window.addEventListener("storage", onStorage);
  }
  return () => {
    listeners.delete(listener);
    if (typeof window !== "undefined") {
      window.removeEventListener("storage", onStorage);
    }
  };
}

export function GeneralSideChatConfirmRow() {
  const webT = useWebT();
  const confirm = useSyncExternalStore(
    subscribeConfirmSideChatClose,
    readConfirmSideChatClose,
    () => true,
  );

  return (
    <V1SettingsRow
      id="side-chat-close-confirmation"
      title={webT("settings.general.sideChat.title")}
      description={webT("settings.general.sideChat.description")}
      resetAction={
        confirm === false ? (
          <V1SettingResetButton
            label={webT("settings.general.sideChat.resetLabel")}
            onClick={() => writeConfirmSideChatClose(true)}
          />
        ) : null
      }
      control={
        <V1SettingsSwitch
          checked={confirm}
          ariaLabel={webT("settings.general.sideChat.title")}
          onCheckedChange={(checked) => writeConfirmSideChatClose(checked)}
        />
      }
    />
  );
}
