// Lazy English catalog group "liveVoiceOrb": loaded ONLY when LiveVoiceOrbHost's lazy chunk
// loads (when a Live Voice call starts), keeping Orb strings out of the entry bundle.
import { registerWebStrings } from "../index.ts";
import ns_liveVoiceOrb from "../translations/en/liveVoiceOrb.json";

registerWebStrings({ ...ns_liveVoiceOrb });
