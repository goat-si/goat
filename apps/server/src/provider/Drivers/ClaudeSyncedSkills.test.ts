import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";

import { discoverClaudeSkills } from "./ClaudeSkills.ts";

const writeSkill = Effect.fn(function* (rootDir: string, folderName: string, content: string) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const skillDirectory = path.join(rootDir, folderName);
  yield* fileSystem.makeDirectory(skillDirectory, { recursive: true });
  yield* fileSystem.writeFileString(path.join(skillDirectory, "SKILL.md"), content);
});

it.layer(NodeServices.layer)("discoverClaudeSkills synced org skills", (it) => {
  it.effect("discovers the signed-in account's synced org skills under anthropic-skills", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const tempDir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-claude-skills-" });
      const configDir = path.join(tempDir, "claude-home");
      const org = "11111111-1111-4111-8111-111111111111";
      const account = "22222222-2222-4222-8222-222222222222";
      const synced = path.join(configDir, "skills", "synced");
      yield* writeSkill(
        path.join(synced, `${org}_${account}`),
        "pdf",
        "---\ndescription: PDFs.\n---\n",
      );
      yield* writeSkill(
        path.join(synced, `33333333-3333-4333-8333-333333333333_${account}`),
        "other-org",
        "# Other org",
      );
      yield* fs.writeFileString(
        path.join(configDir, ".claude.json"),
        JSON.stringify({
          oauthAccount: { organizationUuid: org.toUpperCase(), accountUuid: account },
        }),
      );

      assert.deepEqual(yield* discoverClaudeSkills({ homePath: configDir }), []);
      yield* fs.writeFileString(path.join(synced, `.bucket-${org}_${account}`), "");
      yield* writeSkill(path.join(synced, `${org}_${account}`), "pdf.v2", "# Unsupported name");
      const skills = yield* discoverClaudeSkills({ homePath: configDir });
      assert.deepEqual(skills, [
        {
          name: "anthropic-skills:pdf",
          path: path.join(synced, `${org}_${account}`, "pdf", "SKILL.md"),
          enabled: true,
          scope: "user",
          description: "PDFs.",
        },
      ]);
      yield* fs.writeFileString(
        path.join(configDir, "settings.json"),
        '{"syncClaudeAiSkills":false}',
      );
      assert.deepEqual(yield* discoverClaudeSkills({ homePath: configDir }), []);
      yield* fs.writeFileString(path.join(configDir, "settings.json"), "{}");
      const tokenAccount = "55555555-5555-4555-8555-555555555555";
      yield* writeSkill(path.join(synced, `${org}_${tokenAccount}`), "token-skill", "# Token");
      yield* fs.writeFileString(path.join(synced, `.bucket-${org}_${tokenAccount}`), "");
      assert.deepEqual(
        (yield* discoverClaudeSkills({ homePath: configDir }, undefined, {
          CLAUDE_CODE_OAUTH_TOKEN: "token",
          CLAUDE_CODE_ACCOUNT_UUID: tokenAccount,
        })).map((skill) => skill.name),
        ["anthropic-skills:token-skill"],
      );
    }),
  );

  it.effect("picks the session org's synced bucket and reserves its namespace", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const tempDir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-claude-skills-" });
      const configDir = path.join(tempDir, "claude-home");
      const storedOrg = "11111111-1111-4111-8111-111111111111";
      const sessionOrg = "44444444-4444-4444-8444-444444444444";
      const account = "22222222-2222-4222-8222-222222222222";
      const synced = path.join(configDir, "skills", "synced");
      const bucket = path.join(synced, `${sessionOrg}_${account}`);
      yield* writeSkill(path.join(synced, `${storedOrg}_${account}`), "stored-org", "# Stored");
      yield* writeSkill(bucket, "pdf", "---\ndescription: Synced PDFs.\n---\n");
      yield* fs.writeFileString(path.join(synced, `.bucket-${sessionOrg}_${account}`), "");
      yield* writeSkill(bucket, "docs", "# Docs");
      yield* writeSkill(bucket, "xlsx", "# Sheets");
      const local = path.join(configDir, "skills");
      yield* writeSkill(local, "anthropic-skills", "---\ndescription: Local docs.\n---\n");
      yield* writeSkill(local, "notes", "---\nname: anthropic-skills:notes\n---\n");
      const plugin = path.join(configDir, "plugins", "cache", "shop", "anthropic-skills");
      yield* writeSkill(
        path.join(plugin, "skills"),
        "pdf",
        "---\ndescription: Plugin PDFs.\n---\n",
      );
      yield* writeSkill(path.join(plugin, "skills"), "zip", "# Zip");
      yield* fs.makeDirectory(path.join(plugin, ".claude-plugin"), { recursive: true });
      yield* fs.writeFileString(
        path.join(plugin, ".claude-plugin", "plugin.json"),
        '{"name":"anthropic-skills"}',
      );
      yield* fs.writeFileString(
        path.join(configDir, "plugins", "installed_plugins.json"),
        JSON.stringify({
          plugins: { "anthropic-skills@shop": [{ scope: "user", installPath: plugin }] },
        }),
      );
      yield* fs.writeFileString(
        path.join(configDir, "settings.json"),
        JSON.stringify({
          enabledPlugins: { "anthropic-skills@shop": true },
          skillOverrides: { "anthropic-skills:docs": "off", xlsx: "off", zip: "off" },
        }),
      );
      yield* fs.writeFileString(
        path.join(configDir, ".claude.json"),
        JSON.stringify({ oauthAccount: { organizationUuid: storedOrg, accountUuid: account } }),
      );

      const skills = yield* discoverClaudeSkills({ homePath: configDir }, undefined, {
        CLAUDE_CODE_ORGANIZATION_UUID: sessionOrg,
      });
      assert.deepEqual(
        skills.map((skill) => [skill.name, skill.enabled, skill.description ?? null]),
        [
          ["anthropic-skills:docs", false, null],
          ["anthropic-skills:pdf", true, "Synced PDFs."],
          ["anthropic-skills:xlsx", false, null],
          ["anthropic-skills:zip", true, null],
        ],
      );
    }),
  );
});
