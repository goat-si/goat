// The parts of a theme beyond colors and CSS (`marks`, `backgroundImage`), carried between the host record, this device's
// cache and the active theme without being read here. The entry loads this file, so checks live with the code that paints
// each part: markTheme.ts and themeBackground.ts.

export type ThemeExtraValue = Readonly<Record<string, unknown>>;

export interface ThemeExtras {
  readonly marks?: ThemeExtraValue;
  readonly backgroundImage?: ThemeExtraValue;
  /** `variants.light.marks` and `variants.dark.marks`: a mode's own marks. */
  readonly variantMarks?: ThemeExtraValue;
}

const isObject = (value: unknown): value is ThemeExtraValue =>
  typeof value === "object" && value !== null && !Array.isArray(value);

export function readThemeExtras(source: object): ThemeExtras {
  const raw = source as ThemeExtraValue;
  const variants = raw["variants"];
  const variantMarks = isObject(raw["variantMarks"]) ? { ...raw["variantMarks"] } : {};
  if (isObject(variants)) {
    for (const mode of ["light", "dark"]) {
      const colors = variants[mode];
      if (isObject(colors) && isObject(colors["marks"])) variantMarks[mode] = colors["marks"];
    }
  }
  return {
    ...(isObject(raw["marks"]) ? { marks: raw["marks"] } : {}),
    ...(isObject(raw["backgroundImage"]) ? { backgroundImage: raw["backgroundImage"] } : {}),
    ...(Object.keys(variantMarks).length > 0 ? { variantMarks } : {}),
  };
}
