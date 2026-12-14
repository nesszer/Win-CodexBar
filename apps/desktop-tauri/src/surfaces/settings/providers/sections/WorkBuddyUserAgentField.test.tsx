import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { WorkBuddyUserAgentField } from "./WorkBuddyUserAgentField";

const t = (key: string) => key;

function renderField(cookieSource: string | null, value = "") {
  const onSettingsChange = vi.fn();
  render(
    <WorkBuddyUserAgentField
      value={value}
      cookieSource={cookieSource}
      disabled={false}
      t={t}
      onSettingsChange={onSettingsChange}
    />,
  );
  return { onSettingsChange };
}

const input = () => screen.getByRole("textbox", { name: "WorkBuddyUserAgentLabel" });

describe("WorkBuddyUserAgentField", () => {
  it.each([["auto"], ["off"], [null]])("is hidden for the %s cookie source", (source) => {
    renderField(source, "Mozilla/5.0 Edge fixture");
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("shows the label and help for manual cookies", () => {
    renderField("manual");
    expect(input()).toHaveValue("");
    expect(screen.getByText("WorkBuddyUserAgentHelp")).toBeInTheDocument();
    expect(input()).toHaveAccessibleDescription("WorkBuddyUserAgentHelp");
  });

  it("saves the value as typed on blur", () => {
    const { onSettingsChange } = renderField("manual");
    fireEvent.change(input(), { target: { value: " Mozilla/5.0 Edge fixture " } });
    fireEvent.blur(input());
    expect(onSettingsChange).toHaveBeenCalledWith({ workBuddyUserAgent: " Mozilla/5.0 Edge fixture " });
  });

  it("clears a saved value when emptied", () => {
    const { onSettingsChange } = renderField("manual", "Mozilla/5.0 Edge fixture");
    expect(input()).toHaveValue("Mozilla/5.0 Edge fixture");
    fireEvent.change(input(), { target: { value: "" } });
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(onSettingsChange).toHaveBeenCalledWith({ workBuddyUserAgent: "" });
  });

  it("keeps an edit typed while a save was in flight", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <WorkBuddyUserAgentField
        value={value}
        cookieSource="manual"
        disabled={false}
        t={t}
        onSettingsChange={onSettingsChange}
      />
    );
    const { rerender } = render(field(""));
    fireEvent.change(input(), { target: { value: "Mozilla/5.0 B" } });
    fireEvent.blur(input());
    expect(onSettingsChange).toHaveBeenCalledWith({ workBuddyUserAgent: "Mozilla/5.0 B" });
    fireEvent.change(input(), { target: { value: "Mozilla/5.0 C" } });
    rerender(field("Mozilla/5.0 B"));
    expect(input()).toHaveValue("Mozilla/5.0 C");
  });

  it("saves a restored value while another save is pending", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <WorkBuddyUserAgentField
        value={value}
        cookieSource="manual"
        disabled={false}
        t={t}
        onSettingsChange={onSettingsChange}
      />
    );
    const { rerender } = render(field("Mozilla/5.0 A"));
    fireEvent.change(input(), { target: { value: "Mozilla/5.0 B" } });
    fireEvent.keyDown(input(), { key: "Enter" });
    fireEvent.change(input(), { target: { value: "Mozilla/5.0 A" } });
    fireEvent.blur(input());
    expect(onSettingsChange).toHaveBeenNthCalledWith(1, { workBuddyUserAgent: "Mozilla/5.0 B" });
    expect(onSettingsChange).toHaveBeenNthCalledWith(2, { workBuddyUserAgent: "Mozilla/5.0 A" });
    rerender(field("Mozilla/5.0 B"));
    expect(input()).toHaveValue("Mozilla/5.0 A");
    rerender(field("Mozilla/5.0 A"));
    expect(input()).toHaveValue("Mozilla/5.0 A");
    fireEvent.blur(input());
    expect(onSettingsChange).toHaveBeenCalledTimes(2);
  });

  it("does not save an unchanged value", () => {
    const { onSettingsChange } = renderField("manual", "Mozilla/5.0 Edge fixture");
    fireEvent.blur(input());
    expect(onSettingsChange).not.toHaveBeenCalled();
  });
});
