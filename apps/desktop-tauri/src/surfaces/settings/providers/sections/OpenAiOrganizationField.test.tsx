import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { OpenAiOrganizationField } from "./OpenAiOrganizationField";

const t = (key: string) => key;

function renderField(value = "") {
  const onSettingsChange = vi.fn();
  render(
    <OpenAiOrganizationField value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />,
  );
  return { input: screen.getByRole("textbox", { name: "OpenAiOrganizationIdLabel" }), onSettingsChange };
}

describe("OpenAiOrganizationField", () => {
  it("describes the input with its help text", () => {
    const { input } = renderField();
    expect(input).toHaveAccessibleDescription("OpenAiOrganizationIdHelp");
  });

  it("saves the trimmed organization on blur", () => {
    const { input, onSettingsChange } = renderField();
    fireEvent.change(input, { target: { value: " org-fixture " } });
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenCalledWith({ openAiOrganizationId: "org-fixture" });
  });

  it("clears a saved organization when emptied", () => {
    const { input, onSettingsChange } = renderField("org-saved");
    expect(input).toHaveValue("org-saved");
    fireEvent.change(input, { target: { value: "  " } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onSettingsChange).toHaveBeenCalledWith({ openAiOrganizationId: "" });
  });

  it("shows the trimmed value once a padded save comes back", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <OpenAiOrganizationField value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field(""));
    const input = screen.getByRole("textbox", { name: "OpenAiOrganizationIdLabel" });
    fireEvent.change(input, { target: { value: " org-B " } });
    fireEvent.blur(input);
    rerender(field("org-B"));
    expect(input).toHaveValue("org-B");
  });

  it("keeps an edit typed while a save was in flight", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <OpenAiOrganizationField value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field(""));
    const input = screen.getByRole("textbox", { name: "OpenAiOrganizationIdLabel" });
    fireEvent.change(input, { target: { value: " org-B " } });
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenCalledWith({ openAiOrganizationId: "org-B" });
    fireEvent.change(input, { target: { value: "org-C" } });
    rerender(field("org-B"));
    expect(input).toHaveValue("org-C");
  });

  it("saves a restored value while another save is pending", () => {
    const onSettingsChange = vi.fn();
    const field = (value: string) => (
      <OpenAiOrganizationField value={value} disabled={false} t={t} onSettingsChange={onSettingsChange} />
    );
    const { rerender } = render(field("org-A"));
    const input = screen.getByRole("textbox", { name: "OpenAiOrganizationIdLabel" });
    fireEvent.change(input, { target: { value: "org-B" } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.change(input, { target: { value: " org-A " } });
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenNthCalledWith(1, { openAiOrganizationId: "org-B" });
    expect(onSettingsChange).toHaveBeenNthCalledWith(2, { openAiOrganizationId: "org-A" });
    rerender(field("org-B"));
    expect(input).toHaveValue(" org-A ");
    rerender(field("org-A"));
    expect(input).toHaveValue("org-A");
    fireEvent.blur(input);
    expect(onSettingsChange).toHaveBeenCalledTimes(2);
  });

  it("does not save an unchanged value", () => {
    const { input, onSettingsChange } = renderField("org-saved");
    fireEvent.blur(input);
    expect(onSettingsChange).not.toHaveBeenCalled();
  });
});
