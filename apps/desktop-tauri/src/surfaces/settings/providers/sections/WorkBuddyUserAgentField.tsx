import { useEffect, useState } from "react";
import type { LocaleKey } from "../../../../i18n/keys";
import type { SettingsUpdate } from "../../../../types/bridge";
import { Field } from "../../../../components/FormControls";

interface Props {
  /** Saved `workBuddyUserAgent`. */
  value: string;
  /** WorkBuddy's cookie source; the field shows only for Manual. */
  cookieSource: string | null;
  disabled: boolean;
  t: (key: LocaleKey) => string;
  onSettingsChange: (patch: SettingsUpdate) => void;
}

/**
 * User-Agent pasted with WorkBuddy's manual Cookie header (upstream #4940).
 * Saves the value as typed on blur or Enter, since the backend checks it before
 * trimming; blank clears it.
 */
export function WorkBuddyUserAgentField({ value, cookieSource, disabled, t, onSettingsChange }: Props) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);

  if (cookieSource !== "manual") return null;

  const save = () => {
    if (draft === value) return;
    onSettingsChange({ workBuddyUserAgent: draft });
  };

  return (
    <Field label={t("WorkBuddyUserAgentLabel")} description={t("WorkBuddyUserAgentHelp")}>
      <input
        type="text"
        className="text-input"
        value={draft}
        disabled={disabled}
        spellCheck={false}
        aria-label={t("WorkBuddyUserAgentLabel")}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={save}
        onKeyDown={(e) => {
          if (e.key === "Enter") save();
        }}
      />
    </Field>
  );
}
