#!/usr/bin/env node
// Registers global BOT_DM (context 1) slash commands (/goat, /new, /link) for the Managed Discord app.
// Reads DISCORD_CLIENT_ID and DISCORD_BOT_TOKEN from the environment; never prints secrets.
import { registerDiscordGlobalCommands } from "../src/discordCommands.ts";
import type { Env } from "../src/types.ts";

const clientId = (process.env.DISCORD_CLIENT_ID ?? "").trim();
const botToken = (process.env.DISCORD_BOT_TOKEN ?? "").trim();

if (!clientId || !botToken) {
  console.error("DISCORD_CLIENT_ID and DISCORD_BOT_TOKEN must be set in the environment.");
  process.exit(1);
}

const env = {
  DISCORD_CLIENT_ID: clientId,
  DISCORD_BOT_TOKEN: botToken,
} as unknown as Env;

const res = await registerDiscordGlobalCommands(env, {
  fetch: (input, init) => fetch(input, init),
});

if (!res.ok) {
  console.error(`Discord global command registration failed with HTTP ${res.status ?? "network"}.`);
  process.exit(1);
}

console.log("Registered global BOT_DM Discord commands: /goat, /new, /link");
