import { useEffect, useId, useState } from "react";
import { getErrorReportingConfig, updateSettings } from "../lib/tauri";
import { useLocale } from "../hooks/useLocale";

interface ErrorReportingPromptProps {
  answered: boolean;
}

/**
 * One-time opt-in question for error reports. Nothing is sent or saved until
 * one of the two buttons is pressed; the card then hides for good.
 */
export default function ErrorReportingPrompt({ answered }: ErrorReportingPromptProps) {
  const { t } = useLocale();
  const titleId = useId();
  const [available, setAvailable] = useState(false);
  const [saving, setSaving] = useState(false);
  const [answeredHere, setAnsweredHere] = useState(false);

  useEffect(() => {
    if (answered) return;
    let active = true;
    getErrorReportingConfig()
      .then((config) => {
        if (active) setAvailable(config.available);
      })
      .catch(() => {
        if (active) setAvailable(false);
      });
    return () => {
      active = false;
    };
  }, [answered]);

  if (answered || answeredHere || !available) return null;

  const answer = (errorReportingEnabled: boolean) => {
    setSaving(true);
    updateSettings({ errorReportingEnabled })
      .then(() => setAnsweredHere(true))
      .catch(() => setSaving(false));
  };

  return (
    <section className="error-report-prompt" role="region" aria-labelledby={titleId}>
      <p className="error-report-prompt__title" id={titleId}>
        {t("ErrorReportingPromptTitle")}
      </p>
      <p className="error-report-prompt__body">{t("ErrorReportingHelper")}</p>
      <div className="error-report-prompt__actions">
        <button
          className="error-report-prompt__action"
          disabled={saving}
          onClick={() => answer(true)}
          type="button"
        >
          {t("ErrorReportingPromptAccept")}
        </button>
        <button
          className="error-report-prompt__action"
          disabled={saving}
          onClick={() => answer(false)}
          type="button"
        >
          {t("ErrorReportingPromptDecline")}
        </button>
      </div>
    </section>
  );
}
