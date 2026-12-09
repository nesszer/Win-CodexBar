// @vitest-environment node
import { describe, expect, it } from "vitest";
import { COMMANDS, EVENTS } from "./generated/bridgeNames";

describe("bridge name literals", () => {
  it("keys every generated name by itself or its Rust constant", () => {
    for (const [key, name] of Object.entries(COMMANDS)) expect(name).toBe(key);
    for (const name of Object.values(EVENTS)) expect(name).toMatch(/^[a-z0-9-]+$/);
  });
});
