// @vitest-environment node
import { describe, expect, it } from "vitest";
import {
  resetDescriptionFallback,
  windowDetailText,
} from "./usageWindows";
import { makeRateWindow } from "../test/fixtures";

describe("detail-backed descriptions", () => {
  const amounts = "34.07 EUR / 255.00 EUR · 220.93 EUR remaining";

  it("keeps ordinary descriptions as the reset fallback and shows no detail line", () => {
    const window = makeRateWindow(0, { resetDescription: "Resets in 2h" });

    expect(resetDescriptionFallback(window)).toBe("Resets in 2h");
    expect(windowDetailText(window)).toBeNull();
  });

  it("moves a detail-backed description out of the reset fallback", () => {
    const window = makeRateWindow(0, { resetDescription: ` ${amounts} `, descriptionIsDetail: true });

    expect(resetDescriptionFallback(window)).toBeNull();
    expect(windowDetailText(window)).toBe(amounts);
  });

  it("ignores blank and informational detail-backed descriptions", () => {
    expect(
      windowDetailText(makeRateWindow(0, { resetDescription: "  ", descriptionIsDetail: true })),
    ).toBeNull();
    expect(
      windowDetailText(
        makeRateWindow(0, { resetDescription: amounts, descriptionIsDetail: true, isInformational: true }),
      ),
    ).toBeNull();
  });
});
