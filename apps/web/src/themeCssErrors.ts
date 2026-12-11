// Tells a theme CSS refusal for images or other resources apart from any other invalid CSS, for the Appearance notice
// and theme file import. Same check as GOAT 1's isThemeCssResourceError in packages/shared/src/themeCssErrors.ts:
// it reads the error's name, so it also matches the ThemeCssResourceError the v1 sanitizer throws. Kept local so the
// seam does not reach into the lifted v1 packages.

export function isThemeCssResourceError(error: unknown): boolean {
  return error instanceof Error && error.name === "ThemeCssResourceError";
}
