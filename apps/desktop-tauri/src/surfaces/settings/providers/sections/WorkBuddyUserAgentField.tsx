import { useEffect, useId, useState } from "react";
import type { LocaleKey } from "../../../../i18n/keys";
import type { SettingsUpdate } from "../../../../types/bridge";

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
  const helpId = useId();
  useEffect(() => setDraft(value), [value]);

  if (cookieSource !== "manual") return null;

  const save = () => {
    if (draft === value) return;
    onSettingsChange({ workBuddyUserAgent: draft });
  };

  return (
    // Stacked full-width field, like the Cookie header above it: a User-Agent runs past 100 characters.
    <div>
      <label className="provider-detail-field">
        <span className="provider-detail-field__label">{t("WorkBuddyUserAgentLabel")}</span>
        <input
          type="text"
          className="provider-detail-field__input"
          value={draft}
          disabled={disabled}
          spellCheck={false}
          aria-label={t("WorkBuddyUserAgentLabel")}
          aria-describedby={helpId}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={save}
          onKeyDown={(e) => {
            if (e.key === "Enter") save();
          }}
        />
      </label>
      <div id={helpId} className="provider-detail-helper">
        {t("WorkBuddyUserAgentHelp")}
      </div>
    </div>
  );
}
