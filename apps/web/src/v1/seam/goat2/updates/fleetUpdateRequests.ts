import type { FleetUpdateCheckAnswer } from "../../../../host/fleetUpdateRpc.ts";

// React Compiler cannot compile a component holding try/finally, so the dialog's two host requests keep theirs in
// these module functions. The answer and error handlers run in the same microtask as before: a check's answer inside
// the try (its errors reach onError), an apply's answer after the finally.
export async function requestFleetCheck(
  request: () => Promise<FleetUpdateCheckAnswer>,
  isCurrent: () => boolean,
  onAnswer: (answer: FleetUpdateCheckAnswer) => void,
  onError: (cause: unknown) => void,
  settle: () => void,
): Promise<void> {
  try {
    const answer = await request();
    if (!isCurrent()) return;
    onAnswer(answer);
  } catch (cause) {
    if (!isCurrent()) return;
    onError(cause);
  } finally {
    settle();
  }
}

export async function requestFleetApply<A>(
  request: () => Promise<A>,
  onError: (cause: unknown) => void,
  settle: () => void,
  onAnswer: (answer: A) => void,
): Promise<void> {
  let answer: A;
  try {
    answer = await request();
  } catch (cause) {
    onError(cause);
    return;
  } finally {
    settle();
  }
  onAnswer(answer);
}
