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

  it("shows the picker for a manual source whose backend falls back to a browser", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue(CHOICE);
    renderSection({ providerId: "alibaba", cookieSource: "manual" });
    expect(
      await screen.findByRole("combobox", { name: "ProviderCookieBrowser" }),
    ).toHaveValue("chrome");
  });

  it("shows a load error with a retry", async () => {
    tauriMocks.getProviderBrowserChoice
      .mockRejectedValueOnce("settings unreadable")
      .mockResolvedValueOnce(CHOICE);
    renderSection();
    expect(await screen.findByRole("alert")).toHaveTextContent("settings unreadable");
    fireEvent.click(screen.getByRole("button", { name: "BannerRetry" }));
    expect(
      await screen.findByRole("combobox", { name: "ProviderCookieBrowser" }),
    ).toHaveValue("chrome");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reloads when the provider detail reloads", async () => {
    tauriMocks.getProviderBrowserChoice
      .mockResolvedValueOnce(CHOICE)
      .mockResolvedValueOnce({ selected: "", options: [] });
    const { rerender, container, onChanged } = renderSection({ revision: 1 });
    await screen.findByRole("combobox", { name: "ProviderCookieBrowser" });
    rerender(
      <BrowserChoiceSection
        providerId="gemini"
        cookieSource="auto"
        usageSource="auto"
        revision={2}
        t={(key) => key}
        onChanged={onChanged}
      />,
    );
    await waitFor(() => expect(container).toBeEmptyDOMElement());
  });

  it("offers a retry when a reload fails after the picker was hidden", async () => {
    tauriMocks.getProviderBrowserChoice
      .mockResolvedValueOnce({ selected: "", options: [] })
      .mockRejectedValueOnce("settings unreadable")
      .mockResolvedValueOnce(CHOICE);
    const { rerender, onChanged } = renderSection({ revision: 1 });
    await act(async () => {});
    rerender(
      <BrowserChoiceSection
        providerId="gemini"
        cookieSource="auto"
        usageSource="auto"
        revision={2}
        t={(key) => key}
        onChanged={onChanged}
      />,
    );
    expect(await screen.findByRole("alert")).toHaveTextContent("settings unreadable");
    fireEvent.click(screen.getByRole("button", { name: "BannerRetry" }));
    expect(
      await screen.findByRole("combobox", { name: "ProviderCookieBrowser" }),
    ).toHaveValue("chrome");
  });

  it("ignores a slow retry that finishes after a newer reload", async () => {
    let finishRetry: (choice: typeof CHOICE) => void = () => {};
    tauriMocks.getProviderBrowserChoice
      .mockRejectedValueOnce("settings unreadable")
      .mockReturnValueOnce(
        new Promise<typeof CHOICE>((resolve) => {
          finishRetry = resolve;
        }),
      )
      .mockResolvedValueOnce({ selected: "", options: [] });
    const { rerender, container, onChanged } = renderSection({ revision: 1 });
    fireEvent.click(await screen.findByRole("button", { name: "BannerRetry" }));
    rerender(
      <BrowserChoiceSection
        providerId="gemini"
        cookieSource="auto"
        usageSource="auto"
        revision={2}
        t={(key) => key}
        onChanged={onChanged}
      />,
    );
    await waitFor(() => expect(container).toBeEmptyDOMElement());
    await act(async () => finishRetry(CHOICE));
    expect(container).toBeEmptyDOMElement();
  });

  it("keeps a failed save visible when the detail reloads", async () => {
    tauriMocks.getProviderBrowserChoice.mockResolvedValue(CHOICE);
    tauriMocks.setProviderBrowser.mockRejectedValue("disk full");
    const { rerender, onChanged } = renderSection({ revision: 1 });
    fireEvent.change(
      await screen.findByRole("combobox", { name: "ProviderCookieBrowser" }),
      { target: { value: "edge" } },
    );
    await screen.findByText("disk full");
    rerender(
      <BrowserChoiceSection
        providerId="gemini"
        cookieSource="auto"
        usageSource="auto"
        revision={2}
        t={(key) => key}
        onChanged={onChanged}
      />,
    );
    await act(async () => {});
    expect(screen.getByText("disk full")).toBeInTheDocument();
    expect(onChanged).not.toHaveBeenCalled();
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
