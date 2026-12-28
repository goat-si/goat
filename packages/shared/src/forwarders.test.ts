// @goat2/shared holds no forwarders into @goat2/client: callers import the module where it lives. quotaVerdict.ts stays
// until usageLimitsBoard.ts, its last caller, names @goat2/client itself.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vite-plus/test";

const srcDir = NodePath.dirname(fileURLToPath(import.meta.url));
const FORWARDS_CLIENT = /^export \* from ["']@goat2\/client\b/mu;

it("forwards no module of @goat2/client", () => {
  const forwarders = NodeFS.readdirSync(srcDir, { recursive: true, encoding: "utf8" })
    .filter((file) => file.endsWith(".ts") && !file.includes(".test."))
    .filter((file) => FORWARDS_CLIENT.test(NodeFS.readFileSync(NodePath.join(srcDir, file), "utf8")));
  expect(forwarders.filter((file) => file !== "quotaVerdict.ts")).toEqual([]);
});
