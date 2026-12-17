import { vi } from "vite-plus/test";

vi.mock("../../i18n/I18nProvider", () => ({ useGT: () => (source: string) => source }));

// These jsdom suites load the mobile runtime without an Expo native module registry.
vi.mock("expo", () => ({
  requireNativeModule: () => ({}),
  requireOptionalNativeModule: () => null,
}));

vi.mock("expo-constants", () => ({
  default: { expoConfig: null },
}));

vi.mock("expo-crypto", () => ({
  getRandomBytes: (length: number) => globalThis.crypto.getRandomValues(new Uint8Array(length)),
  randomUUID: () => globalThis.crypto.randomUUID(),
}));

vi.mock("expo-secure-store", () => ({
  isAvailableAsync: async () => false,
}));

vi.mock("react-native-svg", () => ({
  default: () => null,
  Circle: () => null,
  Defs: () => null,
  Ellipse: () => null,
  LinearGradient: () => null,
  Path: () => null,
  RadialGradient: () => null,
  Rect: () => null,
  Stop: () => null,
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(component: T) => component,
  useResolveClassNames: () => ({}),
}));

vi.mock("react-native-reanimated", () => {
  const chain: { duration: () => typeof chain; reduceMotion: () => typeof chain } = {
    duration: () => chain,
    reduceMotion: () => chain,
  };
  return {
    default: {
      View: (props: { readonly children?: unknown }) => props.children ?? null,
    },
    Easing: { bezier: () => "ease", inOut: (fn: unknown) => fn, ease: "ease" },
    FadeIn: chain,
    FadeOut: chain,
    ReduceMotion: { System: "system" },
    useReducedMotion: () => true,
    useSharedValue: (initial: number) => ({ value: initial }),
    useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
    withRepeat: (v: unknown) => v,
    withSequence: (...steps: ReadonlyArray<unknown>) => steps[steps.length - 1],
    withTiming: (v: unknown) => v,
    cancelAnimation: () => {},
    runOnJS: <T extends (...args: never[]) => void>(fn: T) => fn,
  };
});
