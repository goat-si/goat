import { goatThreadFeedLinked } from "../../native/goatThreadFeedLinked";
import { part12Flags } from "../../perf/part12Flags";

/** Flag "mobile.feedThread" is "native" and the native feed (module and view) is linked into this build. */
export function nativeThreadFeedEnabled(): boolean {
  return part12Flags()["mobile.feedThread"] === "native" && goatThreadFeedLinked();
}
