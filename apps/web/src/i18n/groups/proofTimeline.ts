// Lazy English catalog group "proofTimeline": loaded ONLY when ProofTimelineCard's lazy chunk
// loads (on expanding a screen-run row), keeping the first-frame JS bundle untouched.
import { registerWebStrings } from "../index.ts";
import ns_proofTimeline from "../translations/en/proofTimeline.json";

registerWebStrings({ ...ns_proofTimeline });
