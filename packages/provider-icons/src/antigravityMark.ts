// The Antigravity provider mark as vector data, drawn by web (@goat2/provider-icons) and mobile (react-native-svg).
// The silhouette is the Antigravity "A" arch from @lobehub/icons-static-svg 1.107.0 (antigravity-color.svg, MIT). Its
// color, there built from eleven Gaussian-blurred blobs, is rebuilt here as plain gradients over that one path: a
// green-yellow-orange-red sweep across the top, Antigravity blue rising from the middle down, and a lighter blue at
// the lower left tip. Gradients render the same in browsers and react-native-svg and stay sharp at any size, where the
// former 128x128 PNG blurred at 14-24px and on Retina screens.

export interface ProviderMarkStop {
  readonly offset: number;
  readonly color: string;
  readonly opacity?: number;
}

export type ProviderMarkLayer =
  | {
      readonly kind: "linear";
      readonly x1: number;
      readonly y1: number;
      readonly x2: number;
      readonly y2: number;
      readonly stops: ReadonlyArray<ProviderMarkStop>;
    }
  | {
      readonly kind: "radial";
      readonly cx: number;
      readonly cy: number;
      readonly r: number;
      readonly stops: ReadonlyArray<ProviderMarkStop>;
    };

/** One path painted once per layer, bottom layer first; every gradient is in user space of `viewBox`. */
export interface ProviderGradientMark {
  readonly viewBox: string;
  readonly d: string;
  readonly layers: ReadonlyArray<ProviderMarkLayer>;
}

export const antigravityMark: ProviderGradientMark = {
  viewBox: "0 0 24 24",
  d: "M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z",
  layers: [
    {
      kind: "linear",
      x1: 4,
      y1: 0,
      x2: 20,
      y2: 0,
      stops: [
        { offset: 0, color: "#00B95C" },
        { offset: 0.3, color: "#C8D932" },
        { offset: 0.5, color: "#FBBC04" },
        { offset: 0.66, color: "#F9772E" },
        { offset: 0.84, color: "#FC413D" },
      ],
    },
    {
      kind: "linear",
      x1: 12,
      y1: 3.5,
      x2: 12,
      y2: 13.5,
      stops: [
        { offset: 0, color: "#3186FF", opacity: 0 },
        { offset: 1, color: "#3186FF" },
      ],
    },
    {
      kind: "radial",
      cx: 1,
      cy: 23.5,
      r: 6,
      stops: [
        { offset: 0, color: "#749BFF" },
        { offset: 1, color: "#749BFF", opacity: 0 },
      ],
    },
  ],
};
