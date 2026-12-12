import { defineRule } from "@oxlint/plugins";

import type { ESTree } from "@oxlint/plugins";

type CallArgument = ESTree.CallExpression["arguments"][number];

/** Bridge APIs and the position of their command or event name argument. */
const NAME_ARGUMENT = new Map<string, number>([
	["invoke", 0],
	["listen", 0],
	["once", 0],
	["emit", 0],
	["emitTo", 1],
	["useTauriEvent", 0],
]);

/** The called function's name, for `f(...)` and `obj.f(...)`. */
function calleeName(callee: ESTree.CallExpression["callee"]): string | undefined {
	if (callee.type === "Identifier") return callee.name;
	if (callee.type === "MemberExpression" && !callee.computed && callee.property.type === "Identifier") {
		return callee.property.name;
	}
	return undefined;
}

/** The literal text of a string or template argument, if it is one. */
function literalText(argument: CallArgument): string | undefined {
	if (argument.type === "Literal") return typeof argument.value === "string" ? argument.value : undefined;
	if (argument.type === "TemplateLiteral") {
		// The head quasi is the text before the first `${...}`; with no expressions it is the whole template.
		const cooked = argument.quasis[0]?.value.cooked;
		return typeof cooked === "string" ? cooked : undefined;
	}
	return undefined;
}

/**
 * Command and event names passed as literals instead of `COMMANDS.*` /
 * `EVENTS.*` from the generated bridge names. Plugin commands (`plugin:...`)
 * are not in the generated table and stay literal.
 */
export const noLiteralBridgeNamesRule = defineRule({
	meta: {
		type: "problem",
		docs: {
			description:
				"Disallow literal Tauri command and event names; use the generated COMMANDS.* and EVENTS.* constants.",
		},
		messages: {
			literalBridgeName:
				"Use a COMMANDS.* or EVENTS.* constant from src/types/generated/bridgeNames instead of the literal name in {{call}}.",
		},
	},
	create(context) {
		return {
			CallExpression(node) {
				const name = calleeName(node.callee);
				const index = name === undefined ? undefined : NAME_ARGUMENT.get(name);
				if (name === undefined || index === undefined) return;
				const argument = node.arguments[index];
				const text = argument === undefined ? undefined : literalText(argument);
				if (argument === undefined || text === undefined || text.startsWith("plugin:")) return;
				context.report({
					node: argument,
					messageId: "literalBridgeName",
					data: { call: `${name}("${text}")` },
				});
			},
		};
	},
});
