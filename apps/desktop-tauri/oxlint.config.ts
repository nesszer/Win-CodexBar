import { defineConfig } from "oxlint";

export default defineConfig({
	ignorePatterns: ["tools/oxlint/anti-slop/**", "tools/oxlint/codexbar/**"],
	jsPlugins: [
		{ name: "anti-slop", specifier: "./tools/oxlint/anti-slop/index.ts" },
		{ name: "codexbar", specifier: "./tools/oxlint/codexbar/index.ts" },
	],
	rules: {
		"anti-slop/no-object-parameters": "error",
		"anti-slop/no-widen-then-assert": "error",
		"codexbar/no-literal-bridge-names": "error",
	},
	overrides: [
		{
			files: ["**/*.test.ts", "**/*.test.tsx", "**/*.spec.ts", "**/*.spec.tsx"],
			rules: { "codexbar/no-literal-bridge-names": "off" },
		},
		{
			files: ["**/generated/**"],
			rules: { "codexbar/no-literal-bridge-names": "off" },
		},
	],
});
