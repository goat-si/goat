import type { NativeStackNavigationOptions } from "@react-navigation/native-stack";
import { androidWorkspaceDestinationAnimation } from "../../lib/android-workspace-navigation";

export type RoutePresentationKind = "card" | "formSheet" | "fullScreenModal" | "modal";

/** Card routes whose root surface renders `bg-sheet` rather than `bg-screen`. */
const SHEET_SURFACE_CARD_ROUTES: ReadonlySet<string> = new Set([
  "Notes",
  "Note",
  "NoteConflict",
  "Decisions",
  "ThreadFiles",
  "ThreadFile",
  "ProjectFiles",
  "NewTaskFiles",
  "NewTaskFile",
  "ThreadReview",
  "PullRequest",
  "PullRequestFile",
  "PullRequestGuideStop",
  "PullRequestDiscussion",
]);

/**
 * Extracts each route's presentation kind from static screen definitions so root `screenOptions`
 * never overrides `formSheet` or `fullScreenModal` surfaces/animations with card defaults.
 */
export function extractRoutePresentations(
  screens: Readonly<Record<string, unknown>> | undefined,
): Readonly<Record<string, RoutePresentationKind>> {
  if (!screens) return {};
  const result: Record<string, RoutePresentationKind> = {};
  for (const [name, screen] of Object.entries(screens)) {
    const options =
      screen && typeof screen === "object"
        ? (screen as { readonly options?: unknown }).options
        : undefined;
    const rawPresentation =
      options && typeof options === "object"
        ? (options as { readonly presentation?: unknown }).presentation
        : undefined;
    if (
      rawPresentation === "formSheet" ||
      rawPresentation === "fullScreenModal" ||
      rawPresentation === "modal" ||
      rawPresentation === "card"
    ) {
      result[name] = rawPresentation;
    } else {
      result[name] = "card";
    }
  }
  return result;
}

export interface BuildRootStackScreenOptionsInput {
  readonly routeName: string;
  readonly platform: string;
  readonly presentation: RoutePresentationKind;
  readonly usesSplitView: boolean;
  readonly reducedMotion: boolean;
  readonly screenBackgroundColor?: string;
  readonly sheetBackgroundColor?: string;
}

/**
 * Computes theme-matched, gesture-safe, reduced-motion-aware `NativeStackNavigationOptions` for
 * `RootStack` without altering `Home`'s transparent workspace backdrop or making iOS/Android
 * `formSheet` surfaces opaque.
 */
export function buildRootStackScreenOptions(
  input: BuildRootStackScreenOptionsInput,
): NativeStackNavigationOptions {
  const {
    routeName,
    platform,
    presentation,
    usesSplitView,
    reducedMotion,
    screenBackgroundColor,
    sheetBackgroundColor,
  } = input;

  // Never override Home's transparent backdrop or glass/material formSheets.
  if (routeName === "Home" || presentation === "formSheet" || presentation === "modal") {
    return {};
  }

  const isSheetCard = presentation === "card" && SHEET_SURFACE_CARD_ROUTES.has(routeName);

  if (platform === "ios") {
    // Native UIKit `default` push already honors iOS Reduce Motion and preserves interactive
    // edge-swipe back; `NativeColumnContent` already defaults to `bg-screen` when undefined.
    // Only set `contentStyle` on `bg-sheet` card routes so transitions match their surface.
    if (isSheetCard && sheetBackgroundColor) {
      return { contentStyle: { backgroundColor: sheetBackgroundColor } };
    }
    return {};
  }

  if (platform === "android") {
    const splitAnimation = androidWorkspaceDestinationAnimation(routeName, usesSplitView);
    const backgroundColor =
      presentation === "card"
        ? isSheetCard
          ? sheetBackgroundColor ?? screenBackgroundColor
          : screenBackgroundColor
        : undefined;
    const contentStyle = backgroundColor ? { backgroundColor } : undefined;

    if (presentation === "fullScreenModal") {
      return {
        animation: reducedMotion ? "fade" : "fade_from_bottom",
        ...(contentStyle ? { contentStyle } : {}),
      };
    }

    // Settings owns its own `animation: "none"` at screen level on Android.
    if (routeName === "Settings") {
      return contentStyle ? { contentStyle } : {};
    }

    if (splitAnimation !== undefined) {
      return {
        animation: splitAnimation,
        ...(contentStyle ? { contentStyle } : {}),
      };
    }

    return {
      animation: reducedMotion ? "fade" : "slide_from_right",
      ...(contentStyle ? { contentStyle } : {}),
    };
  }

  return {};
}
