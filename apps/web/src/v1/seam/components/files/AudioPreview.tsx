// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/files/AudioPreview.tsx @916b5cc. No audio previews in GOAT 2; the unmount context is v1's (AudioPreview.tsx:13).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { createContext } from "react";

export const AudioPreviewUnmountContext = createContext<((audio: HTMLAudioElement) => void) | null>(
  null,
);
