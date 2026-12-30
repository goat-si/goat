import { isFontFamilyAvailable } from "../appearanceFonts";

export interface LocalFontDataLike {
  readonly family: string;
}

export type QueryLocalFontsFn = () => Promise<ReadonlyArray<LocalFontDataLike>>;

export const CURATED_PROPORTIONAL_FONTS: readonly string[] = [
  // macOS system & classic faces
  "SF Pro",
  "Helvetica Neue",
  "Helvetica",
  "Avenir Next",
  "Avenir",
  "Apple SD Gothic Neo",
  "Hiragino Sans",
  "PingFang SC",
  "Optima",
  "Gill Sans",
  "Futura",
  "Georgia",
  "Palatino",
  "Baskerville",
  // Popular cross-platform / web UI fonts
  "Inter",
  "Inter Variable",
  "Pretendard",
  "IBM Plex Sans",
  "DM Sans",
  "Plus Jakarta Sans",
  "Geist",
  "Roboto",
  "Open Sans",
  "Lato",
  "Noto Sans",
  "Source Sans 3",
  // Windows & Linux system faces
  "Segoe UI",
  "Aptos",
  "Calibri",
  "Arial",
  "Verdana",
  "Tahoma",
  "Ubuntu",
  "Cantarell",
  "DejaVu Sans",
  "Liberation Sans",
  "Fira Sans",
];

export const CURATED_MONOSPACE_FONTS: readonly string[] = [
  // macOS system monospace
  "SF Mono",
  "Menlo",
  "Monaco",
  "Andale Mono",
  // Developer monospace favorites
  "JetBrains Mono",
  "Fira Code",
  "Cascadia Code",
  "Cascadia Mono",
  "Geist Mono",
  "IBM Plex Mono",
  "Source Code Pro",
  "Hack",
  "Inconsolata",
  "Iosevka",
  "Victor Mono",
  "Berkeley Mono",
  "Commit Mono",
  "Maple Mono",
  "Monaspace Neon",
  // Windows & Linux system monospace
  "Consolas",
  "Courier New",
  "DejaVu Sans Mono",
  "Liberation Mono",
  "Ubuntu Mono",
  "Noto Sans Mono",
  "Roboto Mono",
];

export const CURATED_SYSTEM_FONT_FAMILIES: readonly string[] = [
  ...new Set([...CURATED_PROPORTIONAL_FONTS, ...CURATED_MONOSPACE_FONTS]),
].sort((left, right) => left.localeCompare(right));

const INSTALLED_MARKER = Symbol.for("goat2.localFontsFallback");

interface WindowWithLocalFonts extends Window {
  queryLocalFonts?: QueryLocalFontsFn & { [INSTALLED_MARKER]?: boolean };
}

let nativeQueryLocalFonts: QueryLocalFontsFn | null = null;
let fallbackInstalled = false;

function isApplePlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  return /mac|iphone|ipad|ipod/i.test(navigator.platform ?? "");
}

/** Filter the curated list with canvas metrics when available, retaining synthetic SF Pro and SF Mono labels.
 * Without metrics, offer the full list. */
export function resolveCuratedFallbackFonts(): readonly LocalFontDataLike[] {
  const apple = isApplePlatform();
  const probed = CURATED_SYSTEM_FONT_FAMILIES.filter((family) => {
    if (apple && (family === "SF Pro" || family === "SF Mono")) return true;
    return isFontFamilyAvailable(family);
  });
  const families = probed.length >= 4 ? probed : CURATED_SYSTEM_FONT_FAMILIES;
  return families.map((family) => ({ family }));
}

export function hasNativeLocalFontsApi(): boolean {
  return nativeQueryLocalFonts !== null;
}

/** Try native enumeration first so FontFamilyPicker can show the full catalog when permission is granted. */
export function installLocalFontsFallback(targetWindow?: WindowWithLocalFonts): void {
  const win = targetWindow ?? (typeof window !== "undefined" ? (window as WindowWithLocalFonts) : undefined);
  if (!win) return;
  if (fallbackInstalled && win.queryLocalFonts?.[INSTALLED_MARKER]) return;

  const existing = typeof win.queryLocalFonts === "function" ? win.queryLocalFonts : null;
  if (existing && !existing[INSTALLED_MARKER]) {
    nativeQueryLocalFonts = existing;
  } else if (!existing) {
    nativeQueryLocalFonts = null;
  }

  const wrapped: QueryLocalFontsFn & { [INSTALLED_MARKER]?: boolean } = async () => {
    if (nativeQueryLocalFonts) {
      try {
        const nativeFonts = await nativeQueryLocalFonts.call(win);
        if (Array.isArray(nativeFonts) && nativeFonts.length > 0) {
          return nativeFonts;
        }
      } catch {
        // Permission denied or blocked (e.g. non-Electron web / headless browser); fall back cleanly.
      }
    }
    return resolveCuratedFallbackFonts();
  };
  wrapped[INSTALLED_MARKER] = true;

  try {
    Object.defineProperty(win, "queryLocalFonts", {
      configurable: true,
      writable: true,
      value: wrapped,
    });
  } catch {
    try {
      win.queryLocalFonts = wrapped;
    } catch {
      // Frozen or non-writable host window; leave native/absent property untouched.
    }
  }

  // jsdom lacks document.fonts; provide a minimal EventTarget so verbatim makeFontDefaultFamiliesCache works in unit tests.
  if (typeof document !== "undefined" && !document.fonts) {
    try {
      const stubFonts = new EventTarget() as EventTarget & { readonly status: string };
      Object.defineProperty(stubFonts, "status", { value: "loaded", enumerable: true });
      Object.defineProperty(document, "fonts", { configurable: true, value: stubFonts });
    } catch {
      // Non-configurable document.fonts; ignore cleanly.
    }
  }

  fallbackInstalled = true;
}

/** Test-only helper to reinstall cleanly after mocking window.queryLocalFonts. */
export function __resetLocalFontsFallbackForTests(): void {
  fallbackInstalled = false;
  nativeQueryLocalFonts = null;
}

// Install eagerly when imported before lifted FontFamilyPicker.tsx evaluates supportsFontEnumeration().
installLocalFontsFallback();
