// @vitest-environment node
import { describe, expect, it } from "vitest";
import { isClaudeSwapHistoricalProvenance } from "./claudeSwapProvenance";

describe("isClaudeSwapHistoricalProvenance", () => {
  it("accepts the provenance Rust sends", () => {
    expect(isClaudeSwapHistoricalProvenance("source_reported_last_good")).toBe(true);
  });

  it("rejects unknown and prototype names", () => {
    expect(isClaudeSwapHistoricalProvenance("live")).toBe(false);
    expect(isClaudeSwapHistoricalProvenance("constructor")).toBe(false);
  });
});
