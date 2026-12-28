import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { packageMacRelease } from "./package-mac-release.ts";
import { type CommandRunner, GOAT2_ASIDE_ACP_BINARY, GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY } from "./release-types.ts";
import { type SignedCtx, verifyTeamCodeSign } from "./verify-mac-signing.ts";

const TEAM = "U9ATA49N28";

function ctx(): SignedCtx {
  const runner: CommandRunner = async () => ({ exitCode: 0, stdout: "", stderr: `Authority=Developer ID Application: GOAT Inc. (${TEAM})\nTeamIdentifier=${TEAM}\n` });
  return { channel: "nightly", version: "0.1.0", sha: "0".repeat(40), team: TEAM, requireSigning: true, runner, problems: [], checks: [] };
}

describe("the identity macOS privacy grants are saved for", () => {
  const requirement = (identifier: string) =>
    `=identifier "${identifier}" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "${TEAM}"`;

  it("refuses a goat2-host or hc that an existing grant would not match", async () => {
    for (const [name, identifier] of [["goat2-host", "goat2-host"], ["hc", "dev.herdr.core"]] as const) {
      const path = `/app/Contents/Resources/bin/${name}`;
      const asked: string[][] = [];
      const run = (matches: boolean): SignedCtx => {
        const base = ctx();
        const runner: CommandRunner = async (program, args) => {
          if (args.some((arg) => arg.startsWith("-R"))) {
            asked.push([...args]);
            return matches ? { exitCode: 0, stdout: "", stderr: "" } : { exitCode: 3, stdout: "", stderr: `${path}: test-requirement: code failed to satisfy specified code requirement(s)` };
          }
          return base.runner(program, args);
        };
        return { ...base, runner };
      };
      const ok = run(true);
      await verifyTeamCodeSign(ok, path, false, name);
      assert.deepEqual(ok.problems, []);
      assert.deepEqual(asked, [["--verify", "--strict", `-R${requirement(identifier)}`, path]]);

      const changed = run(false);
      await verifyTeamCodeSign(changed, path, false, name);
      assert.match(changed.problems.join("\n"), /saved macOS privacy grants/u, name);
    }
  });

  it("asks nothing more of the other binaries", async () => {
    const other = ctx();
    const seen: string[] = [];
    await verifyTeamCodeSign({ ...other, runner: async (program, args) => { seen.push(...args); return other.runner(program, args); } }, "/app/Contents/Resources/bin/goat2", false, "goat2");
    assert.equal(seen.some((arg) => arg.startsWith("-R")), false);
  });

  for (const name of ["goat2-host", "hc"]) it(`packages no app whose ${name} those grants would not match`, async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-identity-"));
    try {
      const appPath = join(work, "GOAT 2 (Nightly).app");
      const bin = join(appPath, "Contents", "Resources", "bin");
      await mkdir(bin, { recursive: true });
      for (const file of [...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY, "goat2-host", "hc"]) {
        await writeFile(join(bin, file), "binary", { mode: 0o755 });
      }
      const programs: string[] = [];
      const runner: CommandRunner = async (program, args) => {
        programs.push(program);
        if (args.some((arg) => arg.startsWith("-R")) && args.at(-1) === join(bin, name)) {
          return { exitCode: 3, stdout: "", stderr: "code failed to satisfy specified code requirement(s)" };
        }
        return { exitCode: 0, stdout: "", stderr: `CodeDirectory v=20500 size=100 flags=0x10000(runtime)\nTeamIdentifier=${TEAM}\n` };
      };
      await assert.rejects(
        () => packageMacRelease({
          appPath, channel: "nightly", version: "0.1.0-nightly.20261229.1", sha: "a".repeat(40), outputDir: join(work, "out"),
          identity: `Developer ID Application: GOAT Inc. (${TEAM})`, notaryProfile: "goat-notary", repoRoot: work, requireNotarization: true,
        }, runner),
        (e: Error) => e.message.startsWith(`${name}: saved macOS privacy grants`),
      );
      assert.equal(programs.includes("xcrun"), false, "refused before anything is notarized");
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
