// The machine a string describes ("this Mac", "this PC", "this computer"), in every catalog language (coordinator copy
// decision 2026-12-07, UX lane): macOS keeps "Mac", Windows says "PC", Linux says "computer". The platform is the
// machine being described: the desktop bridge's (the computer running this app and its local host), else the browser's.
// Catalog strings name the machine with placeholders that t() fills (index.ts), so callers pass nothing:
//   {machineNoun}                  the noun, where the language's article or demonstrative fits every noun
//   {thisMachine} / {ThisMachine}  French: "ce Mac" / "ce PC" / "cet ordinateur"
//   {machineObj} / {machineSubj}   Korean: the noun with its object / subject particle (Mac을, PC를, 컴퓨터를)
//   {machinePrep}                  Russian: the prepositional form (этом Mac, этом ПК, этом компьютере)
//   {machineGen}                   Russian and German genitive (этого компьютера; dieses PCs, dieses Computers)
//   {machineMid} / {machineEnd}    Japanese and Chinese: spacing around a Latin noun inside and at the end of a phrase
import type { WebLocale } from "./index.ts";

export type MachineKind = "mac" | "windows" | "linux";

/** darwin / win32 / linux from the desktop bridge, or a browser navigator.platform ("MacIntel", "Win32", "Linux x86_64"). */
export function machineKind(platform: string | undefined): MachineKind {
  const p = (platform ?? "").toLowerCase();
  if (p.startsWith("win")) return "windows";
  if (p.startsWith("linux") || p.includes("x11") || p.startsWith("cros")) return "linux";
  return "mac";
}

export function describedMachineKind(): MachineKind {
  if (typeof window === "undefined") return "mac";
  return machineKind(window.goat2Desktop?.platform ?? (typeof navigator === "undefined" ? "" : navigator.platform));
}

type MachineVars = Readonly<Record<string, string>>;
type ByKind = Readonly<Record<MachineKind, MachineVars>>;

const latin = (mac: string, pc: string, computer: string): ByKind => ({
  mac: { machineNoun: mac },
  windows: { machineNoun: pc },
  linux: { machineNoun: computer },
});

// CJK: a Latin noun is set off by spaces ("この Mac を"); a native noun is not ("このコンピューターを").
const cjk = (pc: string, computer: string): ByKind => ({
  mac: { machineNoun: "Mac", machineMid: " Mac ", machineEnd: " Mac" },
  windows: { machineNoun: pc, machineMid: ` ${pc} `, machineEnd: ` ${pc}` },
  linux: { machineNoun: computer, machineMid: computer, machineEnd: computer },
});

const MACHINE_VARS: Readonly<Record<WebLocale, ByKind>> = {
  en: latin("Mac", "PC", "computer"),
  de: {
    mac: { machineNoun: "Mac", machineGen: "Mac" },
    windows: { machineNoun: "PC", machineGen: "PCs" },
    linux: { machineNoun: "Computer", machineGen: "Computers" },
  },
  es: latin("Mac", "PC", "equipo"),
  "pt-BR": latin("Mac", "PC", "computador"),
  fr: {
    mac: { machineNoun: "Mac", thisMachine: "ce Mac", ThisMachine: "Ce Mac" },
    windows: { machineNoun: "PC", thisMachine: "ce PC", ThisMachine: "Ce PC" },
    linux: { machineNoun: "ordinateur", thisMachine: "cet ordinateur", ThisMachine: "Cet ordinateur" },
  },
  ru: {
    mac: { machineNoun: "Mac", machinePrep: "Mac", machineGen: "Mac" },
    windows: { machineNoun: "ПК", machinePrep: "ПК", machineGen: "ПК" },
    linux: { machineNoun: "компьютер", machinePrep: "компьютере", machineGen: "компьютера" },
  },
  ko: {
    mac: { machineNoun: "Mac", machineObj: "Mac을", machineSubj: "Mac이" },
    windows: { machineNoun: "PC", machineObj: "PC를", machineSubj: "PC가" },
    linux: { machineNoun: "컴퓨터", machineObj: "컴퓨터를", machineSubj: "컴퓨터가" },
  },
  ja: cjk("PC", "コンピューター"),
  zh: cjk("PC", "电脑"),
};

export function machineVars(locale: WebLocale, kind: MachineKind = describedMachineKind()): MachineVars {
  return MACHINE_VARS[locale][kind];
}

// Exactly the names above; {machine}, {machineName}, {machines} and {machineId} are caller values naming one machine.
export const MACHINE_FORMS = ["machineNoun", "machineObj", "machineSubj", "machinePrep", "machineGen", "machineMid", "machineEnd", "thisMachine", "ThisMachine"] as const;
export const MACHINE_PLACEHOLDER = new RegExp(`\\{(${MACHINE_FORMS.join("|")})\\}`);
export function namesMachine(template: string): boolean {
  return MACHINE_PLACEHOLDER.test(template);
}

/** English "Mac" / "PC" / "computer", for host messages that are not in the catalogs yet. */
export function machineNounEn(kind: MachineKind = describedMachineKind()): string {
  return MACHINE_VARS.en[kind].machineNoun ?? "Mac";
}
/** English "this Mac" / "this PC" / "this computer". */
export function thisMachineEn(kind: MachineKind = describedMachineKind()): string {
  return `this ${machineNounEn(kind)}`;
}
