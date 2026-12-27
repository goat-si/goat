// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import type { VectorBitmap, VectorRequest } from "./vector-pictures";
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import type { Method } from "./worker-rpc";

export type WordLink =
  | { readonly kind: "external"; readonly url: string }
  | { readonly kind: "internal"; readonly bookmark: string };

export type WordSpan = {
  readonly text: string;
  readonly left: number;
  readonly top: number;
  readonly size: number;
  readonly transform: string;
  readonly dir: "ltr" | "rtl";
  readonly link: WordLink | undefined;
  readonly title: string | undefined;
  readonly after: "br" | "tab" | undefined;
};

export type WordPageSize = {
  readonly width: number;
  readonly height: number;
  readonly background: string | undefined;
};

export const lineHeight = 1.2;
export const layerFont = "sans-serif";

export type WordLayoutStep =
  | { readonly done: false }
  | {
      readonly done: true;
      readonly pages: readonly WordPageSize[];
      readonly kept: readonly boolean[];
    };

export type WordOpened = {
  readonly pages: readonly WordPageSize[];
  readonly loading: boolean;
  /** The document has more pages than are shown. */
  readonly truncated?: boolean;
  /** Parts of the document could not be read and are missing from the pages. */
  readonly damaged?: boolean;
  /** The document links to pictures outside itself, which are never fetched. */
  readonly linkedPictures?: boolean;
};

export type WordMethods = {
  readonly open: Method<
    { readonly bytes: ArrayBuffer; readonly pack: OfficePackBlobs; readonly password?: string | undefined },
    WordOpened
  >;
  readonly layout: Method<undefined, WordLayoutStep>;
  readonly paint: Method<
    { readonly index: number; readonly scale: number; readonly ratio: number },
    | {
        readonly bitmap: ImageBitmap;
        readonly vectors: readonly VectorRequest[];
        /** Pictures were left out. */
        readonly limited?: boolean;
      }
    | undefined
  >;
  readonly vectors: Method<readonly VectorBitmap[], undefined>;
  readonly build: Method<{ readonly index: number }, undefined>;
  readonly text: Method<{ readonly index: number }, readonly WordSpan[]>;
  readonly bookmark: Method<
    { readonly name: string },
    { readonly index: number; readonly y: number } | undefined
  >;
};
