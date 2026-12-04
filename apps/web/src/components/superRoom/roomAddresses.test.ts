import { roomMentionTokens } from "@goat/contracts";
import { expect, it } from "vite-plus/test";
import { roomAddresses } from "./roomAddresses";

it("routes display names with spaces and renders saved instance mentions with the same names", () => {
  const addresses = roomAddresses([
    { handle: "acpRegistry_deepseek_harness", label: "DeepSeek Harness" },
    { handle: "acpRegistry_minimax_code", label: "MiniMax Code" },
    { handle: "codex", label: "Codex" },
  ]);
  const draft = "@DeepSeek Harness @MiniMax Code 请帮 @Codex 测试。a@codex.dev";
  const wire =
    "@acpRegistry_deepseek_harness @acpRegistry_minimax_code 请帮 @codex 测试。a@codex.dev";
  expect(addresses.encode(draft)).toBe(wire);
  expect(addresses.format(wire)).toBe(draft);
  expect(addresses.encode("@CodexExtra")).toBe("@CodexExtra");
});

it("keeps distinct accounts addressable when their names match or shadow another address", () => {
  const addresses = roomAddresses([
    { handle: "first", label: "Team" },
    { handle: "second", label: "Team" },
    { handle: "third", label: "First" },
  ]);
  expect(addresses.name("second")).toBe("second");
  expect(addresses.encode("@first @second @third")).toBe("@first @second @third");
});

it("leaves package names and example addresses literal in both directions", () => {
  const addresses = roomAddresses([{ handle: "test", label: "Test Agent" }]);
  const code = [
    "@test/package",
    "`@test @goat/contracts`",
    "``x ` @test``",
    "~~~ts",
    "@test",
    "~~~",
    "```",
    "@another",
  ].join("\n");
  const message = "@Test Agent review " + code;
  expect(addresses.encode(message)).toBe("@test review " + code);
  expect(addresses.format("@test review " + code)).toBe(message);
  expect(roomMentionTokens(addresses.encode(message))).toEqual(["test"]);
});
