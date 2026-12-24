// @vitest-environment node
import { describe, expect, it } from "vitest";
import { isLanguage } from "./language";

describe("isLanguage", () => {
  it("accepts every language the bridge sends", () => {
    for (const value of ["english", "chinese", "chinesetraditional", "spanish", "ukrainian", "czech"]) {
      expect(isLanguage(value)).toBe(true);
    }
  });

  it("rejects unknown values and object keys", () => {
    expect(isLanguage("klingon")).toBe(false);
    expect(isLanguage("English")).toBe(false);
    expect(isLanguage("toString")).toBe(false);
    expect(isLanguage("")).toBe(false);
  });
});
