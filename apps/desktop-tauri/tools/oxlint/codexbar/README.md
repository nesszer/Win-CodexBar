# Project Oxlint rules

These rules are project-owned, not vendored. Unlike `tools/oxlint/anti-slop`, edit them here directly.
Oxlint loads them through `oxlint.config.ts` (`jsPlugins`, entry `codexbar`).
Test them with `corepack pnpm run test:anti-slop`, which runs each `rules/*.test.ts` through `oxlint/plugins-dev` RuleTester.
