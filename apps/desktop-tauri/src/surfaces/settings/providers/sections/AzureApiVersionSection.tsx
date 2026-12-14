import { useEffect, useMemo, useState } from "react";
import {
  getProviderAzureApiVersion,
  setProviderAzureApiVersion,
} from "../../../../lib/tauri";
import type { LocaleKey } from "../../../../i18n/keys";
import { useLocale } from "../../../../hooks/useLocale";

interface Props {
  providerId: string;
  disabled: boolean;
  onChanged: () => void;
}

const BUILT_IN_OPTIONS: { value: string; labelKey: LocaleKey }[] = [
  { value: "", labelKey: "AzureApiVersionDefault" },
  { value: "v1", labelKey: "AzureApiVersionOpenAiCompatible" },
];

export function AzureApiVersionSection({
  providerId,
  disabled,
  onChanged,
}: Props) {
  const { t } = useLocale();
  const [value, setValue] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let stale = false;
    setError(null);
    void getProviderAzureApiVersion(providerId)
      .then((next) => {
        if (!stale) setValue(next ?? "");
      })
      .catch((reason: unknown) => {
        if (!stale) setError(String(reason));
      });
    return () => {
      stale = true;
    };
  }, [providerId]);

  const options = useMemo(() => {
    const builtIn = BUILT_IN_OPTIONS.map((option) => ({
      value: option.value,
      label: t(option.labelKey),
    }));
    if (!value || builtIn.some((option) => option.value === value)) {
      return builtIn;
    }
    return [...builtIn, { value, label: value }];
  }, [value, t]);

  const handleChange = async (next: string) => {
    if (next === value || busy || disabled) return;
    setBusy(true);
    setError(null);
    try {
      await setProviderAzureApiVersion(providerId, next);
      setValue(next);
      onChanged();
    } catch (reason: unknown) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="provider-detail-section provider-detail-region">
      <h4>{t("AzureApiVersionTitle")}</h4>
      <select
        className="provider-detail-select"
        value={value}
        disabled={disabled || busy}
        aria-label={t("AzureApiVersionTitle")}
        onChange={(event) => void handleChange(event.target.value)}
      >
        {options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </select>
      <p className="provider-detail-helper">
        {t("AzureApiVersionHelp")}
      </p>
      {error && <p className="provider-detail-error">{error}</p>}
    </section>
  );
}
