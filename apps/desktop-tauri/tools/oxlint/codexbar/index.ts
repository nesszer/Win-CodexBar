import { eslintCompatPlugin } from "@oxlint/plugins";

import { noLiteralBridgeNamesRule } from "./rules/no-literal-bridge-names.ts";

/**
 * Project-owned Oxlint rules for this frontend. Unlike `anti-slop`, these are
 * written for this repository and are not vendored from upstream.
 */
const codexbarPlugin = eslintCompatPlugin({
	meta: { name: "codexbar" },
	rules: {
		"no-literal-bridge-names": noLiteralBridgeNamesRule,
	},
});

export default codexbarPlugin;
