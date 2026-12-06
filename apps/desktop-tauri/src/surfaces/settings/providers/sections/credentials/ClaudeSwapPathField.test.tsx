import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ClaudeSwapPathField } from "./ClaudeSwapPathField";

const t = (key: string) => key;

describe("ClaudeSwapPathField", () => {
  it("saves a changed path on blur and on Enter, and skips unchanged values", async () => {
    const onSettingsChange = vi.fn();
    render(
      <ClaudeSwapPathField source="claude-swap" value="~/bin/cswap" disabled={false} t={t} onSettingsChange={onSettingsChange} />,
    );
    const input = screen.getByRole("textbox", { name: "ClaudeSwapExecutablePath" });
    expect((input as HTMLInputElement).value).toBe("~/bin/cswap");
    await act(async () => fireEvent.blur(input));
    expect(onSettingsChange).not.toHaveBeenCalled();

    await act(async () => {
      fireEvent.change(input, { target: { value: "  C:/tools/cswap.exe  " } });
      fireEvent.keyDown(input, { key: "Enter" });
    });
    expect(onSettingsChange).toHaveBeenLastCalledWith({
      claudeSwapExecutablePath: "C:/tools/cswap.exe",
    });
  });

  it("saves the same path again after a failed save restores the saved value", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <ClaudeSwapPathField source="claude-swap" value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field(""));
    const input = screen.getByRole("textbox");
    fireEvent.change(input, { target: { value: "C:/tools/cswap.exe" } });
    fireEvent.blur(input);
    // The settings hook shows the saved path at once, then restores the old value when the save fails.
    rerender(field("C:/tools/cswap.exe"));
    rerender(field(""));
    expect(input).toHaveValue("");
    fireEvent.change(input, { target: { value: "C:/tools/cswap.exe" } });
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenCalledTimes(2);
    expect(onSettingsChange).toHaveBeenLastCalledWith({
      claudeSwapExecutablePath: "C:/tools/cswap.exe",
    });
  });

  it("shows the trimmed path once a padded save comes back", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <ClaudeSwapPathField source="claude-swap" value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field(""));
    const input = screen.getByRole("textbox");
    fireEvent.change(input, { target: { value: "  C:/tools/b.exe  " } });
    fireEvent.blur(input);
    rerender(field("C:/tools/b.exe"));
    expect(input).toHaveValue("C:/tools/b.exe");
  });

  it("keeps an edit typed while a save was in flight", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <ClaudeSwapPathField source="claude-swap" value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field(""));
    const input = screen.getByRole("textbox");
    fireEvent.change(input, { target: { value: "C:/tools/b.exe" } });
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenCalledWith({ claudeSwapExecutablePath: "C:/tools/b.exe" });
    fireEvent.change(input, { target: { value: "C:/tools/c.exe" } });
    rerender(field("C:/tools/b.exe"));
    expect(input).toHaveValue("C:/tools/c.exe");
  });

  it("saves a restored value while another save is pending", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <ClaudeSwapPathField source="claude-swap" value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field("C:/tools/a.exe"));
    const input = screen.getByRole("textbox");
    fireEvent.change(input, { target: { value: "C:/tools/b.exe" } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.change(input, { target: { value: "C:/tools/a.exe" } });
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenNthCalledWith(1, { claudeSwapExecutablePath: "C:/tools/b.exe" });
    expect(onSettingsChange).toHaveBeenNthCalledWith(2, { claudeSwapExecutablePath: "C:/tools/a.exe" });
    rerender(field("C:/tools/b.exe"));
    expect(input).toHaveValue("C:/tools/a.exe");
    rerender(field("C:/tools/a.exe"));
    expect(input).toHaveValue("C:/tools/a.exe");
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenCalledTimes(2);
  });

  it("names the tcr executable while tcr is the source", () => {
    render(
      <ClaudeSwapPathField source="tcr" value="" disabled={false} t={t} onSettingsChange={() => {}} />,
    );
    const input = screen.getByRole("textbox", { name: "ClaudeTcrExecutablePath" });
    expect(input).toHaveAttribute("placeholder", "ClaudeTcrExecutablePathPlaceholder");
    expect(screen.getByText("ClaudeTcrExecutablePathHelp")).toBeTruthy();
    expect(screen.queryByText("ClaudeSwapExecutablePathHelp")).toBeNull();
  });

  it("follows the saved value when it changes elsewhere", () => {
    const { rerender } = render(
      <ClaudeSwapPathField source="claude-swap" value="a" disabled={false} t={t} onSettingsChange={() => {}} />,
    );
    rerender(<ClaudeSwapPathField source="claude-swap" value="b" disabled t={t} onSettingsChange={() => {}} />);
    const input = screen.getByRole("textbox") as HTMLInputElement;
    expect(input.value).toBe("b");
    expect(input.disabled).toBe(true);
  });
});
