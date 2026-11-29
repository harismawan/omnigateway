#!/usr/bin/env bun
/**
 * Writes a throwaway HOME for the real Claude Code client: onboarding done, the
 * work directory trusted, and either a synthetic API key approved or a
 * synthetic claude.ai login stored. Nothing here is a real credential; the
 * values only have to look like one for the client to send them.
 *
 *   bun scripts/capture/claude/mkhome.ts <home> <workdir> <version> apikey|oauth
 *
 * `apikey` prints the key to export as `ANTHROPIC_API_KEY`. `oauth` writes
 * `<home>/.claude/.credentials.json` with an unexpired access token.
 */
import { mkdirSync, writeFileSync } from "node:fs";

const [home, workdir, version, mode] = process.argv.slice(2);
if (home === undefined || workdir === undefined || version === undefined) {
  console.error("usage: mkhome.ts <home> <workdir> <version> apikey|oauth");
  process.exit(2);
}

const SYNTHETIC_API_KEY = `sk-ant-api03-${"C".repeat(86)}-CAPTUREAA`;
const ACCESS = `sk-ant-oat01-${"C".repeat(86)}-CAPTUREAA`;
const REFRESH = `sk-ant-ort01-${"C".repeat(86)}-CAPTUREAA`;

mkdirSync(`${home}/.claude`, { recursive: true });
writeFileSync(
  `${home}/.claude.json`,
  JSON.stringify(
    {
      numStartups: 5,
      theme: "dark",
      hasCompletedOnboarding: true,
      lastOnboardingVersion: version,
      bypassPermissionsModeAccepted: true,
      customApiKeyResponses: { approved: [SYNTHETIC_API_KEY.slice(-20)], rejected: [] },
      projects: {
        [workdir]: {
          hasTrustDialogAccepted: true,
          hasCompletedProjectOnboarding: true,
          allowedTools: [],
        },
      },
    },
    null,
    2,
  ),
);

if (mode === "oauth") {
  writeFileSync(
    `${home}/.claude/.credentials.json`,
    JSON.stringify({
      claudeAiOauth: {
        accessToken: ACCESS,
        refreshToken: REFRESH,
        expiresAt: Date.now() + 8 * 3600_000,
        scopes: ["user:inference", "user:profile", "user:sessions:claude_code"],
        subscriptionType: "max",
      },
    }),
    { mode: 0o600 },
  );
} else {
  console.log(SYNTHETIC_API_KEY);
}
