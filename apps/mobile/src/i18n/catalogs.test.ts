// @effect-diagnostics nodeBuiltinImport:off - reads the committed catalogs and screen sources.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { BOAT_MACHINE_STATUS_LABEL, type BoatMachineStatus } from "@goat2/client/cloud-machines";
import {
  presentFleetConnection,
  presentFleetMachineConnection,
} from "@goat2/client/fleet-connection";
import {
  fleetMachineSubtitle,
  fleetMachineWork,
} from "@goat2/client/fleet-machine-description";
import type { EnvironmentMachineKind, ExecutionEnvironmentPlatformOs } from "@goat2/contracts";
import { hashSource } from "generaltranslation/id";
import { describe, expect, it } from "vite-plus/test";

import { localizedFleetConnectionLabel } from "../features/usage/fleet/fleetLocalization";
import {
  extractIcuPlaceholders,
  scanGtCallsInSource,
  type ExtractedGtCall,
} from "./catalogScanner.test-support";

// `gt generate` cannot rebuild these catalogs here (screens take useGT through I18nProvider), so
// this contract is what keeps them in step with the strings the app renders.
const mobileRoot = NodePath.resolve(__dirname, "../..");
const translationsDir = NodePath.join(mobileRoot, "src/i18n/translations");
const gtConfig: { readonly locales: ReadonlyArray<string> } = JSON.parse(
  NodeFS.readFileSync(NodePath.join(mobileRoot, "gt.config.json"), "utf8"),
);

function readCatalog(locale: string): Record<string, string> {
  return JSON.parse(NodeFS.readFileSync(NodePath.join(translationsDir, `${locale}.json`), "utf8"));
}

function scanMobileGtCalls() {
  const literals: ExtractedGtCall[] = [];
  const nonLiterals: string[] = [];
  const invalidOptions: string[] = [];
  const files = NodeFS.readdirSync(NodePath.join(mobileRoot, "src"), { recursive: true })
    .map(String)
    .filter(
      (file) =>
        /\.tsx?$/.test(file) &&
        !/\.(test\.tsx?|test-support\.tsx?|d\.ts)$/.test(file) &&
        !file.startsWith("i18n/"),
    );
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(mobileRoot, "src", file), "utf8");
    const result = scanGtCallsInSource(file, text);
    literals.push(...result.literals);
    nonLiterals.push(...result.nonLiterals);
    invalidOptions.push(...result.invalidOptions);
  }
  return { literals, nonLiterals, invalidOptions };
}

describe("AST translator scanner and ICU placeholder parser", () => {
  it("extracts aliased hooks, typed SafeGTFn parameters, fallback bindings, and non-first $context", () => {
    const sample = `
      import { useSafeGT, fallbackTranslate, type SafeGTFn } from "./safeGT";
      function Helper(gt: SafeGTFn, { t }: { readonly t: SafeGTFn }) {
        return [
          gt('Single quoted'),
          t(\`Static template\`),
          gt("Copy", { count: 1, $context: "verb" }),
        ];
      }
      function Component(props: { readonly gt?: SafeGTFn }) {
        const translate = useSafeGT();
        const fallback = props.gt ?? fallbackTranslate;
        return [translate("From hook"), fallback("From fallback")];
      }
    `;
    const result = scanGtCallsInSource("sample.tsx", sample);
    expect(result.nonLiterals).toEqual([]);
    expect(result.invalidOptions).toEqual([]);
    expect(result.literals.map((entry) => [entry.source, entry.context])).toEqual([
      ["Single quoted", undefined],
      ["Static template", undefined],
      ["Copy", "verb"],
      ["From hook", undefined],
      ["From fallback", undefined],
    ]);
  });

  it("respects lexical scope shadowing (including for-loops) and rejects dynamic sources or dynamic $context options", () => {
    const sample = `
      import { useSafeGT } from "./safeGT";
      function Component(name: string, extra: Record<string, string>, callbacks: Array<(x: number) => void>) {
        const gt = useSafeGT();
        const shadowed = (gt: (x: number) => number) => gt(42);
        for (const gt of callbacks) {
          gt(42);
        }
        for (const t = useSafeGT(); false; ) {
          t("Loop bound");
        }
        return [
          shadowed((n) => n),
          gt(name),
          gt("Dynamic ctx", { $context: name }),
          gt("Spread opts", { ...extra }),
          gt("Dynamic opts", extra),
        ];
      }
    `;
    const result = scanGtCallsInSource("shadow.tsx", sample);
    expect(result.literals.map((entry) => entry.source)).toEqual(["Loop bound"]);
    expect(result.nonLiterals).toHaveLength(1);
    expect(result.nonLiterals[0]).toContain("name");
    expect(result.invalidOptions).toHaveLength(3);
  });

  it("extracts simple, plural, select, and nested ICU placeholders while ignoring escaped braces", () => {
    expect(extractIcuPlaceholders("Hello {name}, you have {count} items.")).toEqual([
      "count",
      "name",
    ]);
    expect(
      extractIcuPlaceholders(
        "{count, plural, one {{name} sent # file} other {{name} sent # files}}",
      ),
    ).toEqual(["count", "name"]);
    expect(
      extractIcuPlaceholders("{kind, select, bot {{label} bot} other {Main {label}}}"),
    ).toEqual(["kind", "label"]);
    expect(extractIcuPlaceholders("Literal '{notAPlaceholder}' and ''{real}''")).toEqual(["real"]);
  });
});

describe("mobile translation catalogs", () => {
  it("distinguishes Korean archive actions, archived threads and the library", () => {
    const ko = readCatalog("ko");
    const label = (source: string) => ko[hashSource({ source, dataFormat: "ICU" })];
    expect(label("Archive")).toBe("보관");
    expect(label("Archived threads")).toBe("보관된 스레드");
    expect(label("Library")).toBe("라이브러리");
    expect(label("Search library")).toBe("라이브러리 검색");
    expect(label("Filter library")).toBe("라이브러리 필터");
  });

  it("has an English entry keyed by GT's hash for every translated string the app renders", () => {
    const english = readCatalog("en");
    const { literals, nonLiterals, invalidOptions } = scanMobileGtCalls();

    expect(nonLiterals).toEqual([]);
    expect(invalidOptions).toEqual([]);
    expect(literals.length).toBeGreaterThan(0);
    const mismatches = literals.flatMap(({ file, line, source, context }) => {
      const key = hashSource({
        source,
        ...(context === undefined ? {} : { context }),
        dataFormat: "ICU",
      });
      return english[key] === source ? [] : [`${file}:${line}: "${source}" needs ${key}`];
    });
    expect(mismatches).toEqual([]);
  });

  it("gives every shipped locale exactly the English key set", () => {
    const englishKeys = Object.keys(readCatalog("en")).sort();
    for (const locale of gtConfig.locales) {
      expect({ locale, keys: Object.keys(readCatalog(locale)).sort() }).toEqual({
        locale,
        keys: englishKeys,
      });
    }
  });

  it("preserves ICU placeholders across every shipped locale", () => {
    const english = readCatalog("en");
    for (const locale of gtConfig.locales) {
      const catalog = readCatalog(locale);
      const mismatches = Object.entries(english).flatMap(([key, source]) => {
        const expected = extractIcuPlaceholders(source);
        const actual = extractIcuPlaceholders(catalog[key] ?? "");
        return JSON.stringify(expected) === JSON.stringify(actual)
          ? []
          : [`${locale}:${key} expected [${expected.join(",")}] got [${actual.join(",")}]`];
      });
      expect(mismatches).toEqual([]);
    }
  });

  it("keeps Korean terminology consistent (provider = 프로바이더, fork = 분기)", () => {
    const ko = readCatalog("ko");
    const offenders = Object.entries(ko)
      .filter(([, value]) => /제공업체|공급자|포크/.test(value))
      .map(([key, value]) => `${key}: ${value}`);
    expect(offenders).toEqual([]);
  });

  it("keeps the Google sign-in hint free of PKCE jargon in every locale", () => {
    const source =
      "Opens a secure browser sign-in and returns you to GOAT when it finishes. New phones require 1-click approval on Desktop. QR pairing below always works without an account.";
    const key = hashSource({ source, dataFormat: "ICU" });
    expect(readCatalog("en")[key]).toBe(source);
    for (const locale of gtConfig.locales) {
      expect(readCatalog(locale)[key]).toBeTruthy();
      expect(readCatalog(locale)[key]).not.toContain("PKCE");
    }
  });

  it("covers every shared Fleet machine description and connection label in en.json", () => {
    const english = readCatalog("en");
    const observedSources = new Set<string>();
    const capture = (source: string) => {
      observedSources.add(source);
      return source;
    };

    const kinds: ReadonlyArray<EnvironmentMachineKind | null> = [
      "laptop",
      "desktop",
      "server",
      "cloud",
      "linux",
      "mac-mini",
      "mac-studio",
      null,
    ];
    const oses: ReadonlyArray<ExecutionEnvironmentPlatformOs | null> = [
      "darwin",
      "linux",
      "windows",
      null,
    ];
    const boatStatuses = Object.keys(BOAT_MACHINE_STATUS_LABEL) as ReadonlyArray<BoatMachineStatus>;

    for (const os of oses) {
      for (const machineKind of kinds) {
        fleetMachineSubtitle(
          { os, machineKind, subtitle: null, boat: null, viaLabel: "hub" },
          capture,
        );
      }
    }
    for (const status of boatStatuses) {
      fleetMachineSubtitle(
        {
          os: "linux",
          machineKind: "cloud",
          subtitle: null,
          boat: { status, source: "record" },
          viaLabel: null,
        },
        capture,
      );
    }

    fleetMachineWork({ running: 0, attention: 0, reported: 0 }, capture);
    fleetMachineWork({ running: 2, attention: 1, reported: 3 }, capture);

    const connectionInputs = [
      null,
      { phase: "connected" as const, error: null, unreachable: false },
      { phase: "connecting" as const, error: null, unreachable: false },
      { phase: "reconnecting" as const, error: null, unreachable: false },
      { phase: "reconnecting" as const, error: "timed out", unreachable: true },
      { phase: "reconnecting" as const, error: "auth", unreachable: false },
      { phase: "error" as const, error: "auth", unreachable: false },
      { phase: "unsupported" as const, error: "old", unreachable: false },
      { phase: "offline" as const, error: null, unreachable: false },
      { phase: "available" as const, error: null, unreachable: false },
    ];
    const untranslatedLabels: string[] = [];
    const checkConnectionLabel = (label: string) => {
      let called = false;
      localizedFleetConnectionLabel(label, (source) => {
        called = true;
        observedSources.add(source);
        return source;
      });
      if (!called) untranslatedLabels.push(label);
    };
    for (const input of connectionInputs) {
      checkConnectionLabel(presentFleetConnection(input).label);
    }
    for (const status of boatStatuses) {
      checkConnectionLabel(presentFleetMachineConnection({ status, source: "record" }, null).label);
    }
    expect(untranslatedLabels).toEqual([]);

    const missing = [...observedSources]
      .sort()
      .flatMap((source) => {
        const key = hashSource({ source, dataFormat: "ICU" });
        return english[key] === source ? [] : [`"${source}" needs ${key}`];
      });
    expect(missing).toEqual([]);
  });
});

it("localizes the route failure exit in Korean and every mobile catalog", () => {
  const key = hashSource({ source: "Go back", dataFormat: "ICU" });
  expect(readCatalog("ko")[key]).toBe("뒤로 가기");
  for (const locale of gtConfig.locales) expect(readCatalog(locale)[key]?.trim()).toBeTruthy();
  const stack = NodeFS.readFileSync(NodePath.join(mobileRoot, "src/Stack.tsx"), "utf8");
  expect(stack).toContain('label: gt("Go back")');
});
