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

  it("does not save an unchanged value", () => {
    const { input, onSettingsChange } = renderField("org-saved");
    fireEvent.blur(input);
    expect(onSettingsChange).not.toHaveBeenCalled();
  });
});
