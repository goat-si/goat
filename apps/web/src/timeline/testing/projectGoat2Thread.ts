import { type Goat2ThreadInput, type ProjectedThread, projectGoat2Lines, withStreaming } from "../projectThread.ts";

/** A whole thread as timelineProjection.ts composes it, without its caches: the lines, then the items still streaming. */
export function projectGoat2Thread(input: Goat2ThreadInput): ProjectedThread {
  return withStreaming(projectGoat2Lines(input.threadId, input.lines, input.childCards, undefined, input.isBotThread, input.botResultSeed), input);
}
