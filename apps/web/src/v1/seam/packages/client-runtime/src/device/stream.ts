// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): the DeviceScreenSize type of v1
// packages/client-runtime/src/device/stream.ts:17-25 @916b5ccc1b2, read by the lifted preview layout. GOAT 2 has no device
// streams.
export interface DeviceScreenSize {
  readonly width: number;
  readonly height: number;
  readonly orientation: "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right";
  readonly screenId?: number;
  readonly supportsHingeAngle?: boolean;
}
