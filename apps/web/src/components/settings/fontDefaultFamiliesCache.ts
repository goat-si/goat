interface FontDefaultFamilies {
  readonly sans: string;
  readonly code: string;
}

/** Recheck labels after web fonts load and on window focus because fonts may have been installed meanwhile. */
export function makeFontDefaultFamiliesCache(
  fonts: EventTarget & { readonly status: string },
  windowTarget: EventTarget,
) {
  let cached: FontDefaultFamilies | undefined;
  const forget = () => {
    cached = undefined;
  };
  fonts.addEventListener("loadingdone", forget);
  windowTarget.addEventListener("focus", forget);
  return {
    get(probe: () => FontDefaultFamilies): FontDefaultFamilies {
      if (cached !== undefined) return cached;
      const families = probe();
      if (fonts.status === "loaded") cached = families;
      return families;
    },
  };
}
