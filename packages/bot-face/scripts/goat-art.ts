// GOAT's head as the apps draw it today, for the rig generator. This package is a leaf and may not import the app's art,
// so test/rest-art.test.ts holds the eyes and mouths to it, and the head to the outline the apps draw.
import type { FaceState } from "../src/engine/types.ts";

/** Face, two ears, two horns. */
export const GOAT_HEAD = [
  "M5.5 13 a6.5 7.1 0 1 1 13 0 a6.5 7.1 0 1 1 -13 0 Z",
  "M6.2 10.4 C5.7 11.2 4.9 12.1 4 12.4 C3.5 12.55 2.95 12.4 2.75 11.9 C2.55 11.4 2.75 10.6 3.1 10 C3.7 9 4.9 8.1 6 7.6 C6.8 7.25 7.6 7.05 8.6 7.1 Z",
  "M15.4 7.1 C16.4 7.05 17.2 7.25 18 7.6 C19.1 8.1 20.3 9 20.9 10 C21.25 10.6 21.45 11.4 21.25 11.9 C21.05 12.4 20.5 12.55 20 12.4 C19.1 12.1 18.3 11.2 17.8 10.4 Z",
  "M8.3 7.8 C8.1 6.2 8.3 4.7 9 3.6 C9.8 4.5 10.5 5.6 10.9 6.9 Z",
  "M13.1 6.9 C13.5 5.6 14.2 4.5 15 3.6 C15.7 4.7 15.9 6.2 15.7 7.8 Z",
].join(" ");

export const GOAT_STROKE = 1.35;

interface EyeArt {
  /** One of the two is empty. */
  readonly fill: string;
  readonly stroke: string;
}

export interface GoatArt {
  readonly left: EyeArt;
  readonly right: EyeArt;
  readonly mouth: string | null;
  readonly opacity: number;
}

export const GOAT_ART: Record<"idle" | "reading" | "working" | "connecting" | "waiting" | "failed" | "finished", GoatArt> = {
  idle: {
    left: { fill: "M8.104 11.361 A0.9 0.9 0 0 1 9.894 11.549 L9.696 13.439 A0.9 0.9 0 0 1 7.906 13.251 Z", stroke: "" },
    right: { fill: "M14.106 11.549 A0.9 0.9 0 0 1 15.896 11.361 L16.094 13.251 A0.9 0.9 0 0 1 14.304 13.439 Z", stroke: "" },
    mouth: null,
    opacity: 1,
  },
  reading: {
    left: { fill: "M8.164 12.349 A0.81 0.81 0 0 1 9.776 12.518 L9.636 13.851 A0.81 0.81 0 0 1 8.024 13.682 Z", stroke: "" },
    right: { fill: "M14.224 12.518 A0.81 0.81 0 0 1 15.836 12.349 L15.976 13.682 A0.81 0.81 0 0 1 14.364 13.851 Z", stroke: "" },
    mouth: "M10.9 16.45 H13.1",
    opacity: 1,
  },
  working: {
    left: { fill: "M8.017 12.487 A0.9 0.9 0 0 1 9.808 12.675 L9.783 12.913 A0.9 0.9 0 0 1 7.992 12.725 Z", stroke: "" },
    right: { fill: "M14.192 12.675 A0.9 0.9 0 0 1 15.983 12.487 L16.008 12.725 A0.9 0.9 0 0 1 14.217 12.913 Z", stroke: "" },
    mouth: "M10.95 16.05 Q12 16.6 13.05 16.05",
    opacity: 1,
  },
  connecting: {
    left: { fill: "M8 12.053 L9.8 12.053 A0.9 1.554 0 0 1 8 12.053 Z", stroke: "" },
    right: { fill: "M14.2 12.053 L16 12.053 A0.9 1.554 0 0 1 14.2 12.053 Z", stroke: "" },
    mouth: null,
    opacity: 0.72,
  },
  waiting: {
    left: { fill: "", stroke: "M7.5 13 Q8.9 11.2 10.3 13" },
    right: { fill: "M14.106 11.549 A0.9 0.9 0 0 1 15.896 11.361 L16.094 13.251 A0.9 0.9 0 0 1 14.304 13.439 Z", stroke: "" },
    mouth: "M10.75 15.85 Q12 16.75 13.25 15.85",
    opacity: 1,
  },
  failed: {
    left: { fill: "", stroke: "M10.1 12.1 L7.7 13.2" },
    right: { fill: "", stroke: "M13.9 12.1 L16.3 13.2" },
    mouth: "M10.75 16.6 Q12 15.7 13.25 16.6",
    opacity: 1,
  },
  finished: {
    left: { fill: "", stroke: "M7.5 13.3 Q8.9 10.9 10.3 13.3" },
    right: { fill: "", stroke: "M13.7 13.3 Q15.1 10.9 16.5 13.3" },
    mouth: "M10.4 15.65 Q12 17.1 13.6 15.65",
    opacity: 1,
  },
};
