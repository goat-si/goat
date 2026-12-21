import {
  alternateComposerDispatchAction,
  type ActiveTurnComposerAction,
} from "@goat2/client-runtime/state/composer-dispatch";

import type { FollowUpBehavior } from "../../lib/followUpBehavior";

export interface ComposerSendPresentation {
  readonly label: string;
  readonly icon:
    | "arrow.up"
    | "tray.and.arrow.up"
    | "checkmark"
    | "list.number"
    | "arrow.turn.left.up";
  readonly action: ActiveTurnComposerAction | null;
  readonly alternate: ActiveTurnComposerAction | null;
  readonly offersFollowUpChoice: boolean;
}

const ACTION_LABEL: Record<ActiveTurnComposerAction, string> = {
  queue: "Queue",
  steer: "Steer",
  restart: "Restart",
};

export function isComposerDeliveryDeferred(input: {
  readonly isDraft: boolean;
  readonly isRemoteMachineTarget: boolean;
  readonly connectionState: string;
  readonly queueCount: number;
  readonly attachmentsUploading: boolean;
}): boolean {
  // Fleet machine New Tasks start directly on that machine rather than queuing into the local outbox (#6591).
  if (input.isDraft && input.isRemoteMachineTarget) return false;
  return input.connectionState !== "connected" || input.queueCount > 0 || input.attachmentsUploading;
}

export function resolveComposerSendPresentation(input: {
  readonly editingQueuedMessage: boolean;
  readonly running: boolean;
  readonly localCommand?: boolean;
  readonly canSteer: boolean;
  readonly followUpBehavior: FollowUpBehavior;
  readonly deliveryDeferred: boolean;
}): ComposerSendPresentation {
  if (input.editingQueuedMessage) {
    return {
      label: "Update queued message",
      icon: "checkmark",
      action: null,
      alternate: null,
      offersFollowUpChoice: false,
    };
  }
  if (!input.running || input.localCommand) {
    return {
      label: input.deliveryDeferred && !input.localCommand ? "Queue" : "Send",
      icon: input.deliveryDeferred && !input.localCommand ? "tray.and.arrow.up" : "arrow.up",
      action: null,
      alternate: null,
      offersFollowUpChoice: false,
    };
  }
  const action: ActiveTurnComposerAction = input.canSteer ? input.followUpBehavior : "queue";
  const alternate = alternateComposerDispatchAction(action);
  return {
    label: ACTION_LABEL[action],
    icon: action === "steer" ? "arrow.turn.left.up" : "list.number",
    action,
    alternate: input.canSteer ? alternate : null,
    offersFollowUpChoice: input.canSteer,
  };
}
