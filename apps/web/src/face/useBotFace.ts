// The face hooks: the state a face shows, with its hold (v1 apps/web/src/components/goatBot/useGoatBotFace.ts:31-46
// @916b5ccc1b2), and the face's seat on the page's stage, which decides whether it moves.
import { advanceGoatBotFace, goatBotFaceKey, type GoatBotFaceInput } from "@goat2/client/runtime/goatBot/face";
import { type GoatBotFaceState } from "@goat2/client/bot-face-head";
import { useEffect, useState } from "react";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { FaceSeat, type FaceSubject } from "./faceStage.ts";

/**
 * The face to show. It re-reads the clock only when the inputs change or a hold, the finished
 * beat or the sleep threshold passes, so an idle face never re-renders on its own.
 */
export function useGoatBotFaceState(input: GoatBotFaceInput): GoatBotFaceState {
  const key = goatBotFaceKey(input);
  // The clock is read inside the updaters so a restarted render gets the current time.
  const [track, setTrack] = useState(() => advanceGoatBotFace(null, input, Date.now()));
  const due = useDeadlinePassed(track.wakeAt);
  if (track.key !== key || due) {
    setTrack((previous) => advanceGoatBotFace(previous, input, Date.now()));
  }
  return track.hold.shown;
}

/** Gives a face its seat on the page's stage (faceStage.ts). null never moves. Returns the ref of the face's box. */
export function useFaceSeat(subject: FaceSubject | null): FaceSeat["attach"] {
  const [seat] = useState(() => new FaceSeat());
  // ratchet-allow react-effect-hooks -- hands the face's state to the stage outside React, which draws without renders.
  useEffect(() => seat.update(subject));
  return seat.attach;
}
