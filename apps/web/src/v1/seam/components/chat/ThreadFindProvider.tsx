// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/ThreadFindProvider.tsx @916b5cc. No find-in-thread bar in GOAT 2 yet: the timeline gets no find state (v1's null context).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { createContext } from "react";

export const ThreadFindTimelineContext = createContext<{ readonly findOpen?: boolean } | null>(null);
