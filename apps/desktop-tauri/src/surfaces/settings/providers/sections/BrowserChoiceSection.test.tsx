import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauriMocks = vi.hoisted(() => ({
  getProviderBrowserChoice: vi.fn(),
  setProviderBrowser: vi.fn(),
}));

vi.mock("../../../../lib/tauri", () => tauriMocks);

import { BrowserChoiceSection } from "./BrowserChoiceSection";

const OPTIONS = [
  { value: "", label: "Automatic" },
  { value: "chrome", label: "Google Chrome" },
  { value: "edge", label: "Microsoft Edge" },
];

const CHOICE = { selected: "chrome", options: OPTIONS };

function renderSection(
  overrides: Partial<Parameters<typeof BrowserChoiceSection>[0]> = {},
) {
  const onChanged = vi.fn();
  const result = render(
    <BrowserChoiceSection
      providerId="gemini"
      cookieSource="auto"
      usageSource="auto"
      t={(key) => key}
      onChanged={onChanged}
      {...overrides}
    />,
  );
  return { ...result, onChanged };
}

describe("BrowserChoiceSection", () => {
  beforeEach(() => {
    tauriMocks.getProviderBrowserChoice.mockReset();
    tauriMocks.setProviderBrowser.mockReset();
  });

  it("stays hidden when the cookie source is manual or off", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue(CHOICE);
    const manual = renderSection({ cookieSource: "manual" });
    await act(async () => {});
    expect(manual.container).toBeEmptyDOMElement();
    manual.unmount();

    const off = renderSection({ cookieSource: "off" });
    await act(async () => {});
    expect(off.container).toBeEmptyDOMElement();
  });

  it("stays hidden when no browser options are offered", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue({
      selected: "",
      options: [],
    });
    const { container } = renderSection();
    await waitFor(() =>
      expect(tauriMocks.getProviderBrowserChoice).toHaveBeenCalledWith("gemini"),
    );
    await act(async () => {});
    expect(container).toBeEmptyDOMElement();
  });

  it("shows the picker when the provider has no cookie source control", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue(CHOICE);
    renderSection({ cookieSource: null });
    const select = await screen.findByRole("combobox", {
      name: "ProviderCookieBrowser",
    });
    expect(select).toHaveValue("chrome");
  });

  it("stays hidden with no cookie source control and empty options", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue({
      selected: "",
      options: [],
    });
    const { container } = renderSection({ cookieSource: null });
    await waitFor(() =>
      expect(tauriMocks.getProviderBrowserChoice).toHaveBeenCalledWith("gemini"),
    );
    await act(async () => {});
    expect(container).toBeEmptyDOMElement();
  });

  it("reloads the choice when the usage source changes", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue(CHOICE);
    const { rerender, onChanged } = renderSection({
      providerId: "venice",
      cookieSource: null,
      usageSource: "auto",
    });
    await waitFor(() =>
      expect(tauriMocks.getProviderBrowserChoice).toHaveBeenCalledTimes(1),
    );
    rerender(
      <BrowserChoiceSection
        providerId="venice"
        cookieSource={null}
        usageSource="web"
        t={(key) => key}
        onChanged={onChanged}
      />,
    );
    await waitFor(() =>
      expect(tauriMocks.getProviderBrowserChoice).toHaveBeenCalledTimes(2),
    );
  });

  it("shows the saved browser as unavailable", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue({
      selected: "brave",
      options: [
        { value: "", label: "Automatic" },
        { value: "chrome", label: "Google Chrome" },
        { value: "brave", label: "Brave (unavailable)" },
      ],
    });
    renderSection();
    const select = await screen.findByRole("combobox", {
      name: "ProviderCookieBrowser",
    });
    expect(select).toHaveValue("brave");
    expect(
      screen.getByRole("option", { name: "Brave (unavailable)" }),
    ).toBeInTheDocument();
  });

  it("saves the chosen browser and refreshes the detail", async () => {
    tauriMocks.getProviderBrowserChoice
      .mockResolvedValueOnce(CHOICE)
      .mockResolvedValueOnce({ ...CHOICE, selected: "edge" });
    tauriMocks.setProviderBrowser.mockResolvedValue(undefined);
    const { onChanged } = renderSection();
    const select = await screen.findByRole("combobox", {
      name: "ProviderCookieBrowser",
    });
    fireEvent.change(select, { target: { value: "edge" } });
    await waitFor(() => {
      expect(tauriMocks.setProviderBrowser).toHaveBeenCalledWith("gemini", "edge");
      expect(onChanged).toHaveBeenCalledTimes(1);
    });
    expect(tauriMocks.getProviderBrowserChoice).toHaveBeenCalledTimes(2);
    await waitFor(() => expect(select).toHaveValue("edge"));
  });
});
