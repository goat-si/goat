// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import type { VectorBitmap, VectorRequest } from "./vector-pictures";
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import type { Method } from "./worker-rpc";

export type SlideSummary = {
  readonly width: number;
  readonly height: number;
  readonly hidden: boolean;
  readonly notes: string | undefined;
};

export type SlidePainted =
  | {
      readonly kind: "painted";
      readonly bitmap: ImageBitmap;
      readonly vectors: readonly VectorRequest[];
    }
  | { readonly kind: "failed" }
  | { readonly kind: "cancelled" };

export type SlideMethods = {
  readonly open: Method<
    { readonly bytes: ArrayBuffer; readonly pack: OfficePackBlobs },
    readonly SlideSummary[]
  >;
  readonly paint: Method<{ readonly index: number; readonly density: number }, SlidePainted>;
  readonly vectors: Method<readonly VectorBitmap[], void>;
};
