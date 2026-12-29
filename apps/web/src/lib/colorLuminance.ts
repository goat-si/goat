export interface RgbColor {
  readonly r: number;
  readonly g: number;
  readonly b: number;
}

/** WCAG 2.2 relative luminance of an sRGB color with channels in 0..1. */
export function relativeLuminanceUnit(color: RgbColor): number {
  const linear = (channel: number) =>
    channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  return 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
}

/** WCAG 2.2 relative luminance of an 8-bit sRGB color (channels in 0..255). */
export function relativeLuminance(color: RgbColor): number {
  return relativeLuminanceUnit({ r: color.r / 255, g: color.g / 255, b: color.b / 255 });
}

export function contrastRatio(a: RgbColor, b: RgbColor): number {
  const [low, high] = [relativeLuminance(a), relativeLuminance(b)].sort((x, y) => x - y) as [
    number,
    number,
  ];
  return (high + 0.05) / (low + 0.05);
}
