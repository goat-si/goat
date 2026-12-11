// Seam for v1 apps/web/src/hooks/FileMetadataThreadProvider.tsx (goat 916b5ccc1b2). The terminal hook reads this context.
import type { ScopedThreadRef } from "@goat2/contracts";
import { createContext } from "react";

export const FileMetadataThreadContext = createContext<ScopedThreadRef | null>(null);
