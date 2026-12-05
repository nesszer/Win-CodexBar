import { useEffect, useRef, useState } from "react";
import type { LocaleKey } from "../../../../../i18n/keys";
import type { ClaudeSwapAccountSource, SettingsUpdate } from "../../../../../types/bridge";
import { Field } from "../../../../../components/FormControls";

interface Props {
  /** Saved `claudeSwapExecutablePath`. */
  value: string;
  /** Saved `claudeSwapSource`; picks the tool the label and help name. */
  source: ClaudeSwapAccountSource;
  disabled: boolean;
  t: (key: LocaleKey) => string;
  onSettingsChange: (patch: SettingsUpdate) => void;
}

const SOURCE_TEXT: Record<
  ClaudeSwapAccountSource,
  { label: LocaleKey; help: LocaleKey; placeholder: LocaleKey }
> = {
  "claude-swap": {
    label: "ClaudeSwapExecutablePath",
    help: "ClaudeSwapExecutablePathHelp",
    placeholder: "ClaudeSwapExecutablePathPlaceholder",
  },
  tcr: {
    label: "ClaudeTcrExecutablePath",
    help: "ClaudeTcrExecutablePathHelp",
    placeholder: "ClaudeTcrExecutablePathPlaceholder",
  },
};

/**
 * claude-swap executable path (macOS inline field of the claude-swap toggle),
 * shown directly under "Read accounts from claude-swap" only while it is on. Saves the trimmed
 * path on blur or Enter. A failed save puts the saved value back in the field. The copy
 * names the selected source's executable, which runs with that source's list arguments.
 */
export function ClaudeSwapPathField({ value, source, disabled, t, onSettingsChange }: Props) {
  const [draft, setDraft] = useState(value);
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
  const text = SOURCE_TEXT[source] ?? SOURCE_TEXT["claude-swap"];

  const save = () => {
    const next = draft.trim();
    // Compare with the pending save, so restoring the old value while another is in flight still saves.
    if (next === (submitted.current ?? value.trim())) return;
    submitted.current = next;
    onSettingsChange({ claudeSwapExecutablePath: next });
  };

  return (
    <Field label={t(text.label)} description={t(text.help)}>
      <input
        type="text"
        className="text-input"
        value={draft}
        disabled={disabled}
        spellCheck={false}
        aria-label={t(text.label)}
        placeholder={t(text.placeholder)}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={save}
        onKeyDown={(e) => {
          if (e.key === "Enter") save();
        }}
      />
    </Field>
  );
}
