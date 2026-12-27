import type { ScopedThreadRef } from "@goat2/contracts";

export type ThreadContextDropRef = ScopedThreadRef & { readonly title?: string };

