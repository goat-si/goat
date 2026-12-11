// Seam (G20) for v1 apps/web/src/components/chat/guestShareAvailability.ts @916b5ccc1b2:
// Guest sharing is not available in GOAT 2 yet.
import type { EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

export const canShareWithGuestAtom = Atom.family((_environmentId: EnvironmentId) => Atom.make(false));
