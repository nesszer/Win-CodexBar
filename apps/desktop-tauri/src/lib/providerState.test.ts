// @vitest-environment node
import { describe, expect, it } from "vitest";
import { describeProviderState } from "./providerState";

describe("describeProviderState", () => {
  it.each([
    ["ready", false, "ProviderStatusOk"],
    ["needsAuthentication", true, "ProviderIssueAuthRequired"],
    ["expiredSession", true, "ProviderIssueSessionExpired"],
    ["localRuntimeOffline", true, "ProviderIssueLocalRuntimeOffline"],
    ["unknown", true, "ProviderIssueUnknown"],
  ] as const)(
    "maps %s to a safe descriptor",
    (kind, isProblem, labelKey) => {
      expect(describeProviderState(kind)).toEqual({
        kind,
        isProblem,
        labelKey,
      });
    },
  );

  it("treats null and undefined as the unknown problem state", () => {
    expect(describeProviderState(null)).toEqual({
      kind: "unknown",
      isProblem: true,
      labelKey: "ProviderIssueUnknown",
    });
    expect(describeProviderState(undefined)).toEqual({
      kind: "unknown",
      isProblem: true,
      labelKey: "ProviderIssueUnknown",
    });
  });
});
