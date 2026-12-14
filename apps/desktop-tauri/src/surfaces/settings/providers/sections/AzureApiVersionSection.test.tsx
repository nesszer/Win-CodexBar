import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { getProviderAzureApiVersion } from "../../../../lib/tauri";
import { AzureApiVersionSection } from "./AzureApiVersionSection";

vi.mock("../../../../lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../../lib/tauri")>()),
  getProviderAzureApiVersion: vi.fn(),
  setProviderAzureApiVersion: vi.fn(),
}));

vi.mock("../../../../hooks/useLocale", () => ({
  useLocale: () => ({ t: (key: string) => key }),
}));

describe("AzureApiVersionSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(getProviderAzureApiVersion).mockResolvedValue(null);
  });

  it("renders its heading, select label, built-in options and helper through locale keys", async () => {
    render(<AzureApiVersionSection providerId="azure" disabled={false} onChanged={() => {}} />);

    expect(screen.getByRole("heading", { name: "AzureApiVersionTitle" })).toBeInTheDocument();
    const select = await screen.findByRole("combobox", { name: "AzureApiVersionTitle" });
    expect(select).toHaveValue("");
    expect(screen.getByRole("option", { name: "AzureApiVersionDefault" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "AzureApiVersionOpenAiCompatible" })).toBeInTheDocument();
    expect(screen.getByText("AzureApiVersionHelp")).toBeInTheDocument();
  });

  it("lists a saved custom version as its own option", async () => {
    vi.mocked(getProviderAzureApiVersion).mockResolvedValue("2024-02-01");
    render(<AzureApiVersionSection providerId="azure" disabled={false} onChanged={() => {}} />);

    expect(await screen.findByRole("option", { name: "2024-02-01" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "AzureApiVersionTitle" })).toHaveValue("2024-02-01");
  });
});
