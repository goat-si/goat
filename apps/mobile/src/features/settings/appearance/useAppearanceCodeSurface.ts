import { useMemo } from "react";
import { useWindowDimensions } from "react-native";

import {
  resolveMobileCodeSurface,
  type ResolvedMobileCodeSurface,
} from "../../../lib/appearancePreferences";
import { createNativeReviewDiffStyle } from "../../review/nativeReviewDiffAdapter";
import { createNativeSourceStyle } from "../../files/nativeSourceFileAdapter";
import { useAppearancePreferences } from "./AppearancePreferencesProvider";

export function useAppearanceCodeSurface(): {
  readonly codeSurface: ResolvedMobileCodeSurface;
  readonly codeWordBreak: boolean;
  readonly nativeSourceStyle: ReturnType<typeof createNativeSourceStyle>;
  readonly nativeReviewDiffStyle: ReturnType<typeof createNativeReviewDiffStyle>;
} {
  const { appearance } = useAppearancePreferences();
  const { fontScale } = useWindowDimensions();
  // React Native line numbers follow the system text size, so their gutter does too.
  const codeSurface = useMemo(
    () => resolveMobileCodeSurface(appearance.codeFontSize, fontScale),
    [appearance.codeFontSize, fontScale],
  );
  // Native views scale their own text (Android) or draw at the given sizes (iOS): no system scale here.
  const nativeCodeSurface = useMemo(
    () => resolveMobileCodeSurface(appearance.codeFontSize),
    [appearance.codeFontSize],
  );
  const nativeSourceStyle = useMemo(() => createNativeSourceStyle(nativeCodeSurface), [nativeCodeSurface]);
  const nativeReviewDiffStyle = useMemo(
    () => createNativeReviewDiffStyle(nativeCodeSurface, appearance.codeWordBreak),
    [appearance.codeWordBreak, nativeCodeSurface],
  );

  return {
    codeSurface,
    codeWordBreak: appearance.codeWordBreak,
    nativeSourceStyle,
    nativeReviewDiffStyle,
  };
}
