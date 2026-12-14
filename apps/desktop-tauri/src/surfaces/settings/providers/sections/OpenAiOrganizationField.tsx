import { useEffect, useId, useRef, useState } from "react";
import type { LocaleKey } from "../../../../i18n/keys";
import type { SettingsUpdate } from "../../../../types/bridge";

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
  const helpId = useId();
  // The trimmed draft last sent to the backend, until the saved value comes back.
  const submitted = useRef<string | null>(null);
  useEffect(() => {
    const sent = submitted.current;
    // An earlier save came back while a later one is still pending: wait for it.
    if (sent !== null && value !== sent) return;
    submitted.current = null;
    // Keep edits typed while a save was in flight.
    setDraft((current) => (sent === null || current.trim() === sent ? value : current));
  }, [value]);

  const save = () => {
    const next = draft.trim();
    // Compare with the pending save, so restoring the old value while another is in flight still saves.
    if (next === (submitted.current ?? value.trim())) return;
    submitted.current = next;
    onSettingsChange({ openAiOrganizationId: next });
  };

  return (
    // Stacked full-width field like Project ID: organization IDs run to about 28 characters.
    <div>
      <label className="provider-detail-field">
        <span className="provider-detail-field__label">{t("OpenAiOrganizationIdLabel")}</span>
        <input
          type="text"
          className="provider-detail-field__input"
          value={draft}
          disabled={disabled}
          spellCheck={false}
          aria-label={t("OpenAiOrganizationIdLabel")}
          aria-describedby={helpId}
          placeholder={t("OpenAiOrganizationIdPlaceholder")}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={save}
          onKeyDown={(e) => {
            if (e.key === "Enter") save();
          }}
        />
      </label>
      <div id={helpId} className="provider-detail-helper">
        {t("OpenAiOrganizationIdHelp")}
      </div>
    </div>
  );
}
