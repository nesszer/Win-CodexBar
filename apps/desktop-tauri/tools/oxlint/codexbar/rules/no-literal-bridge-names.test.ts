import { RuleTester } from "oxlint/plugins-dev";

import { noLiteralBridgeNamesRule } from "./no-literal-bridge-names.ts";

const tsxTester = new RuleTester({ languageOptions: { parserOptions: { lang: "tsx" } } });
const tsTester = new RuleTester({ languageOptions: { parserOptions: { lang: "ts" } } });
const flagged = (call: string) => ({ messageId: "literalBridgeName", data: { call } });

tsxTester.run("codexbar/no-literal-bridge-names", noLiteralBridgeNamesRule, {
	valid: [
		"invoke<void>(COMMANDS.quit_app);",
		"listen(EVENTS.SETTINGS_CHANGED, handler);",
		"emitTo(\"settings\", EVENTS.SETTINGS_CHANGED);",
		'invoke("plugin:window|close");',
		'// listen("provider-updated") used to be literal',
		'/** invoke("quit_app") */',
		"const help = 'invoke(\"quit_app\")';",
		"const url = `https://example.invalid/${listen}`;",
		'const path = "a//b"; const label = "listen";',
		'obj["invoke"]("quit_app");',
	],
	invalid: [
		{
			code: [
				'invoke("get_bootstrap_state");',
				"invoke<Record<string, number>>('get_currency_rates', {});",
				'listen<ProviderUsageSnapshot>(\n  "provider-updated",\n  handler,\n);',
				"useTauriEvent(`settings-changed`, handler, []);",
				'once("refresh-complete", handler);',
			].join("\n"),
			errors: [
				flagged('invoke("get_bootstrap_state")'),
				flagged('invoke("get_currency_rates")'),
				flagged('listen("provider-updated")'),
				flagged('useTauriEvent("settings-changed")'),
				flagged('once("refresh-complete")'),
			],
		},
		{
			code: 'emitTo(target, "settings-changed");',
			errors: [flagged('emitTo("settings-changed")')],
		},
		{
			code: 'const path = "a//b"; listen("provider-updated", handler);',
			errors: [flagged('listen("provider-updated")')],
		},
		{
			code: "listen(`provider-${id}`, handler);",
			errors: [flagged('listen("provider-")')],
		},
	],
});

tsTester.run("codexbar/no-literal-bridge-names (ts)", noLiteralBridgeNamesRule, {
	valid: [
		"const n = <number>1; listen(EVENTS.SETTINGS_CHANGED, handler);",
	],
	invalid: [
		{
			// In .ts, <number>1 is a type assertion, so the call on the next line still parses.
			code: 'const n = <number>1;\nlisten("provider-updated", handler);',
			errors: [flagged('listen("provider-updated")')],
		},
	],
});
