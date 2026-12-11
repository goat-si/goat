import { View } from "react-native";

export function mediaRatioGlyphSize(ratio: string, size = 20): { width: number; height: number } {
  const [w, h] = ratio.split(":").map(Number);
  if (!w || !h || !Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return { width: size, height: size };
  return { width: Math.max(3, size * w / Math.max(w, h)), height: Math.max(3, size * h / Math.max(w, h)) };
}

export function MediaRatioGlyph({ ratio }: { readonly ratio: string }) {
  return <View accessibilityElementsHidden className="rounded-sm border border-foreground-muted" style={mediaRatioGlyphSize(ratio, 16)} />;
}
