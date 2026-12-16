// Lazy English catalog group "liveVoiceOrb": loaded with the Live session chunk (liveVoiceSession.ts, the
// first module that names these keys) and with the panel chunk, keeping Live strings out of the entry bundle.
import { registerWebStrings } from "../index.ts";
import ns_liveVoiceOrb from "../translations/en/liveVoiceOrb.json";

registerWebStrings({ ...ns_liveVoiceOrb });
