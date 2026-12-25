// The parts of MediaStudioOnDemand.tsx under their own names. The page loads them once it is on screen (MediaStudioMode.tsx),
// and a part that is drawn earlier loads them itself. When they did not load, a menu says so with a retry.
import { createElement, useSyncExternalStore, type ComponentProps, type ComponentType } from "react";
import { useWebT } from "../../i18n/index.ts";

type Parts = typeof import("./MediaStudioOnDemand.tsx");
interface Loaded { readonly parts: Parts | null; readonly failed: boolean }

let loaded: Loaded = { parts: null, failed: false };
let pending: Promise<void> | null = null;
const listeners = new Set<() => void>();
function settle(next: Loaded): void {
  loaded = next;
  for (const listener of [...listeners]) listener();
}

/** Loads the parts once; after a failure the next call fetches them again. */
export function loadMediaStudioParts(): Promise<void> {
  pending ??= import("./MediaStudioOnDemand.tsx").then(
    (parts) => settle({ parts, failed: false }),
    () => {
      pending = null;
      settle({ parts: null, failed: true });
    },
  );
  return pending;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  void loadMediaStudioParts();
  return () => {
    listeners.delete(listener);
  };
}
const read = () => loaded;

function LoadFailed() {
  const t = useWebT();
  return (
    <div role="alert" className="ms-list" data-media-parts-failed="">
      <span className="ms-hint">{t("app.chunkLoadFailed")}</span>
      <button type="button" className="ms-row" onClick={() => void loadMediaStudioParts()}>
        <span className="ms-row-label">{t("app.errorBoundary.tryAgain")}</span>
      </button>
    </div>
  );
}

function part<Name extends keyof Parts>(name: Name, Failed: ComponentType | null = LoadFailed) {
  return function MediaStudioPart(props: ComponentProps<Parts[Name]>) {
    const { parts, failed } = useSyncExternalStore(subscribe, read, read);
    if (parts) return createElement(parts[name] as unknown as ComponentType<object>, props);
    return failed && Failed ? <Failed /> : null;
  };
}

export const ModelOptions = part("ModelOptions");
export const AddMenu = part("AddMenu");
export const FormatOptions = part("FormatOptions");
export const OptionsSheet = part("OptionsSheet");
/** Only names what a switch already did: without its chunk the options themselves still show the new values. */
export const SwitchNotice = part("SwitchNotice", null);
