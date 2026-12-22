// The quiet "Pause 4h · Turn off · Settings" line shared by the chat message footer and the briefing card.
import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { useProactiveControls } from "./proactiveClient.ts";

/** The quiet "Pause 4h · Turn off · Settings" line under a proactive message and on the briefing card. */
export function ProactiveControlRow(): ReactNode {
  const tr = useWebT();
  const controls = useProactiveControls();
  return (
    <div className="proactive-controls" data-proactive-controls="">
      <div role="group" aria-label={tr("botHome.proactive.controlsLabel")} className="proactive-controls-row">
        <button
          type="button"
          className="proactive-control"
          data-proactive-pause=""
          disabled={controls.busy || !controls.enabled || controls.pausedIndefinitely}
          onClick={() => void controls.pause4h()}
        >
          {tr("botHome.proactive.pause4h")}
        </button>
        <span aria-hidden="true">·</span>
        <button
          type="button"
          className="proactive-control"
          data-proactive-turn-off=""
          disabled={controls.busy || !controls.enabled}
          onClick={() => void controls.turnOff()}
        >
          {tr("botHome.proactive.turnOff")}
        </button>
        <span aria-hidden="true">·</span>
        <button type="button" className="proactive-control" data-proactive-open-settings="" onClick={controls.openSettings}>
          {tr("botHome.proactive.settings")}
        </button>
      </div>
      {controls.error ? (
        <div role="alert" className="proactive-controls-error" data-proactive-control-error="">
          {controls.error}
        </div>
      ) : null}
    </div>
  );
}
