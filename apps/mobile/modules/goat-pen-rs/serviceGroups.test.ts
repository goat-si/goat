import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

import { PEN_SERVICE_GROUPS, PEN_SERVICE_NATIVE_CLASS } from "../../src/lib/penServicesSwitch";

// The pen_services groups are declared three times (JS switch, Swift, Kotlin) and only a native build reads the
// native ones. These checks keep the names, registration lines and the single Events declaration in step.
const MODULE_DIR = import.meta.dirname;
const IOS_DIR = NodePath.join(MODULE_DIR, "ios");
const KOTLIN_DIR = NodePath.join(MODULE_DIR, "android/src/main/java/expo/modules/goatpenrs");
const read = (...parts: Array<string>) => NodeFS.readFileSync(NodePath.join(...parts), "utf8");
const swiftModule = read(IOS_DIR, "GoatPenRsModule.swift");
const kotlinModule = read(KOTLIN_DIR, "GoatPenRsModule.kt");
const swiftRegistry = read(IOS_DIR, "GoatPenRsServiceGroups.swift");
const kotlinRegistry = read(KOTLIN_DIR, "GoatPenRsServiceGroups.kt");
const constantName = (group: string) => group.replace(/[A-Z]/g, (c) => "_" + c).toUpperCase() + "_SERVICE_GROUP";

describe("GoatPenRs service groups", () => {
  it.each(PEN_SERVICE_GROUPS.map((group) => [group, PEN_SERVICE_NATIVE_CLASS[group]] as const))(
    "%s is GoatPenRs.%s in its own Swift and Kotlin file, registered by the module",
    (group, jsName) => {
      const swift = read(IOS_DIR, "GoatPenRs+" + jsName + ".swift");
      expect(swift).toContain('static let ' + group + ' = GoatPenRsServiceGroup(id: "' + group + '", jsName: "' + jsName + '"');
      expect(swift).toContain("func " + group + "Definition() -> ClassDefinition");
      expect(swift).toContain('StaticFunction("version")');
      expect(swiftModule).toMatch(new RegExp("^    " + group + "Definition\\(\\)$", "m"));

      const kotlin = read(KOTLIN_DIR, "GoatPenRs" + jsName + ".kt");
      expect(kotlin).toContain("internal val " + constantName(group) + ' = GoatPenRsServiceGroup(id = "' + group + '", jsName = "' + jsName + '"');
      expect(kotlin).toContain("internal fun GoatPenRsModule." + group + "Definition(builder: ModuleDefinitionBuilder)");
      expect(kotlin).toContain('StaticFunction("version")');
      expect(kotlinModule).toMatch(new RegExp("^    " + group + "Definition\\(this\\)$", "m"));

      // A group's own Events() call would replace the module's on Android.
      expect(swift).not.toMatch(/\bEvents\(/);
      expect(kotlin).not.toMatch(/\bEvents\(/);
    },
  );

  it("lists the groups in the JS order in both registries", () => {
    expect(swiftRegistry).toContain("static let all: [GoatPenRsServiceGroup] = [" + PEN_SERVICE_GROUPS.map((g) => "." + g).join(", ") + "]");
    const kotlinList = kotlinRegistry.match(/val all: List<GoatPenRsServiceGroup> = listOf\(([^)]*)\)/)?.[1] ?? "";
    expect(kotlinList.split(",").map((s) => s.trim()).filter(Boolean)).toEqual(PEN_SERVICE_GROUPS.map(constantName));
  });

  it("declares the module's events once, through the group registry", () => {
    expect(swiftModule.match(/\bEvents\(/g)).toHaveLength(1);
    expect(swiftModule).toContain("Events(GoatPenRsServiceGroups.events(core: [");
    expect(kotlinModule.match(/\bEvents\(/g)).toHaveLength(1);
    expect(kotlinModule).toContain("Events(GoatPenRsServiceGroups.events(GOAT_PEN_RS_CORE_EVENTS))");
  });

  it("has a native file for no group the JS switch does not know", () => {
    const swiftGroups = NodeFS.readdirSync(IOS_DIR).filter((name) => /^GoatPenRs\+\w+\.swift$/.test(name)).sort();
    expect(swiftGroups).toEqual(PEN_SERVICE_GROUPS.map((g) => "GoatPenRs+" + PEN_SERVICE_NATIVE_CLASS[g] + ".swift").sort());
  });
});
