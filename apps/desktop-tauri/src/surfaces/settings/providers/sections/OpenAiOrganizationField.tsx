import { useEffect, useState } from "react";
import type { LocaleKey } from "../../../../i18n/keys";
import type { SettingsUpdate } from "../../../../types/bridge";
import { Field } from "../../../../components/FormControls";

interface Props {
  /** Saved `openAiOrganizationId`. */
  value: string;
  disabled: boolean;
  t: (key: LocaleKey) => string;
  onSettingsChange: (patch: SettingsUpdate) => void;
}

/**
 * OpenAI API organization (upstream `OPENAI_ORGANIZATION_ID`), sent only on the
 * legacy credit balance request. Saves the trimmed value on blur or Enter; blank clears it.
 */
export function OpenAiOrganizationField({ value, disabled, t, onSettingsChange }: Props) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);

  const save = () => {
    const next = draft.trim();
    if (next === value.trim()) return;
    onSettingsChange({ openAiOrganizationId: next });
  };

  return (
    <Field label={t("OpenAiOrganizationIdLabel")} description={t("OpenAiOrganizationIdHelp")}>
      <input
        type="text"
        className="text-input"
        value={draft}
        disabled={disabled}
        spellCheck={false}
        aria-label={t("OpenAiOrganizationIdLabel")}
        placeholder={t("OpenAiOrganizationIdPlaceholder")}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={save}
        onKeyDown={(e) => {
          if (e.key === "Enter") save();
        }}
      />
    </Field>
  );
}
