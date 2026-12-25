// The parts of MediaStudioOnDemand.tsx under their own names. The page loads them once it is on screen (MediaStudioMode.tsx),
// and a part that is drawn earlier loads them itself. When they did not load, a menu says so with a retry.
import { createElement, useSyncExternalStore, type ComponentProps, type ComponentType } from "react";
import { useWebT } from "../../i18n/index.ts";
import { onDemand } from "./onDemand.ts";

type Parts = typeof import("./MediaStudioOnDemand.tsx");
const parts = onDemand(() => import("./MediaStudioOnDemand.tsx"));

/** Loads the parts once; after a failure the next call fetches them again. */
export function loadMediaStudioParts(): Promise<void> {
  return parts.load().then(() => undefined, () => undefined);
}

function subscribe(listener: () => void): () => void {
  void loadMediaStudioParts();
  return parts.subscribe(listener);
}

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
    const { value, failed } = useSyncExternalStore(subscribe, parts.read, parts.read);
    if (value) return createElement(value[name] as unknown as ComponentType<object>, props);
    return failed && Failed ? <Failed /> : null;
  };
}

export const ModelOptions = part("ModelOptions");
export const AddMenu = part("AddMenu");
export const FormatOptions = part("FormatOptions");
export const OptionsSheet = part("OptionsSheet");
/** Only names what a switch already did: without its chunk the options themselves still show the new values. */
export const SwitchNotice = part("SwitchNotice", null);
/** Pointing at the gallery or the prompt loads the chunk again when it did not load; a tile's actions show on hover or focus. */
export const TileActions = part("TileActions", null);
export const MaskButton = part("MaskButton", null);
