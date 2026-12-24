import type { LocaleKey } from "../../../../i18n/keys";

export interface UsageSourceOption {
  value: string;
  label: string;
  labelKey?: LocaleKey;
  description: string;
  descriptionKey?: LocaleKey;
}

export interface UsageSourcePolicy {
  options: readonly UsageSourceOption[];
  hideCookieSourceValues?: readonly string[];
}

const POLICIES: Readonly<Record<string, UsageSourcePolicy>> = {
  grok: {
    options: [
      { value: "auto", label: "Auto", description: "Tries the local Grok login first, then browser cookies." },
      { value: "cli", label: "Grok CLI", description: "Uses the locally selected Grok login principal only." },
      { value: "oauth", label: "SuperGrok OAuth", description: "Uses the local SuperGrok OAuth principal only, without browser cookies." },
      { value: "web", label: "Browser cookies", description: "Uses the configured grok.com browser session only." },
    ],
  },
  alibabatokenplan: {
    options: [
      { value: "auto", label: "Auto", description: "Tries the signed-in Bailian CLI first, then browser cookies." },
      { value: "cli", label: "Bailian CLI", description: "Uses the locally signed-in Bailian CLI only." },
      { value: "web", label: "Browser cookies", description: "Uses the configured Model Studio / Bailian browser session only." },
    ],
    hideCookieSourceValues: ["cli"],
  },
  antigravity: {
    options: [
      {
        value: "auto",
        label: "Auto",
        description: "Auto skips agy reports without account identity for selected or injected Google accounts. Try Local API / agy CLI to use the local app or agy's signed-in account, which may differ.",
      },
      {
        value: "cli",
        label: "Local API / agy CLI",
        description: "Uses the local Antigravity app or agy's signed-in account, which may differ from the selected Google account.",
      },
      {
        value: "oauth",
        label: "Google OAuth",
        description: "Reads quota from the Google API with the Antigravity OAuth credentials saved in ~/.codexbar/antigravity/oauth_creds.json.",
      },
    ],
  },
  nous: {
    options: [
      { value: "auto", label: "Auto", description: "Uses the Hermes Agent login or the configured Nous token." },
      { value: "oauth", label: "Hermes OAuth", description: "Uses the read-only Nous Portal token from Hermes Agent." },
    ],
  },
  hyper: {
    options: [
      { value: "auto", label: "Auto", description: "Tries the Charm Hyper browser session, then the configured API key." },
      { value: "web", label: "Browser session", description: "Uses the selected hyper.charm.land browser session only." },
      { value: "oauth", label: "API", description: "Uses the configured Charm Hyper API key only." },
    ],
  },
  groq: {
    options: [
      { value: "auto", label: "Auto", description: "Tries the console.groq.com browser session, then Enterprise Prometheus metrics with the API key." },
      { value: "web", label: "Browser session", description: "Uses the console.groq.com browser session or manual cookie header only." },
      { value: "oauth", label: "API", description: "Uses the configured API key for Enterprise Prometheus metrics only." },
    ],
  },
  zed: {
    options: [
      {
        value: "auto",
        label: "Auto",
        labelKey: "ProviderSourceAutoShort",
        description: "Uses the Zed editor credential; the browser session is used only when Browser session is selected.",
        descriptionKey: "ProviderZedUsageSourceAutoHelp",
      },
      {
        value: "oauth",
        label: "API",
        labelKey: "ProviderSourceApiShort",
        description: "Uses the Zed editor credential only.",
        descriptionKey: "ProviderZedUsageSourceApiHelp",
      },
      {
        value: "web",
        label: "Browser session",
        labelKey: "ProviderZedBrowserSession",
        description: "Reads token spend from the zed.dev browser session or manual cookie header only, with no editor-credential fallback.",
        descriptionKey: "ProviderZedUsageSourceWebHelp",
      },
    ],
  },
  gemini: {
    options: [
      {
        value: "auto",
        label: "Auto",
        labelKey: "ProviderSourceAutoShort",
        description: "Uses the Gemini CLI login; the Gemini app browser session is used only when Gemini app is selected.",
        descriptionKey: "ProviderGeminiUsageSourceAutoHelp",
      },
      {
        value: "cli",
        label: "Gemini CLI",
        labelKey: "ProviderGeminiCli",
        description: "Uses the Gemini CLI login only.",
        descriptionKey: "ProviderGeminiUsageSourceCliHelp",
      },
      {
        value: "web",
        label: "Gemini app",
        labelKey: "ProviderGeminiApp",
        description: "Reads the Gemini app 5-hour and weekly limits from the selected gemini.google.com browser session or manual cookie header only, with no Gemini CLI fallback.",
        descriptionKey: "ProviderGeminiUsageSourceWebHelp",
      },
    ],
    hideCookieSourceValues: ["auto", "cli"],
  },
  gitkraken: {
    options: [
      { value: "auto", label: "Auto", description: "Uses the configured GitKraken access token." },
      { value: "oauth", label: "API", description: "Uses the configured GitKraken access token only." },
    ],
  },
  bifrost: {
    options: [
      { value: "auto", label: "Auto", description: "Uses the configured Bifrost gateway and virtual key." },
      { value: "oauth", label: "API", description: "Uses the configured Bifrost gateway and virtual key only." },
    ],
  },
  aixy: {
    options: [
      { value: "auto", label: "Auto", description: "Uses the configured Aixy API key." },
      { value: "oauth", label: "API", description: "Uses the configured Aixy API key only." },
    ],
  },
  muse: {
    options: [
      { value: "auto", label: "Auto", description: "Uses the local Muse Code device login." },
      { value: "oauth", label: "Muse Code login", description: "Uses the local Muse Code device-code login only." },
    ],
  },
  venice: {
    options: [
      {
        value: "auto",
        label: "Auto",
        description: "Uses the Venice API key or token account; browser sessions are used only when Web is selected.",
      },
      {
        value: "oauth",
        label: "API",
        description: "Uses the Venice API key or token account only.",
      },
      {
        value: "web",
        label: "Browser session",
        description: "Reads Venice subscription credits from the selected browser session or manual cookie header.",
      },
    ],
  },
  // Upstream #5138: a Token Plan API key wins in Auto; Web keeps the console session.
  mimo: {
    options: [
      {
        value: "auto",
        label: "Auto",
        description: "Uses the configured Token Plan API key; browser cookies are read only when no key is saved in Settings.",
        descriptionKey: "ProviderMiMoUsageSourceAutoHelp",
      },
      {
        value: "oauth",
        label: "API",
        description: "Uses the configured Token Plan API key only; browser cookies are never read.",
        descriptionKey: "ProviderMiMoUsageSourceApiHelp",
      },
      {
        value: "web",
        label: "Browser cookies",
        labelKey: "ProviderMiMoBrowserCookies",
        description: "Uses the mimo.mi.com browser session or manual cookie header only.",
        descriptionKey: "ProviderMiMoUsageSourceWebHelp",
      },
    ],
    hideCookieSourceValues: ["oauth"],
  },
  commandcode: {
    options: [
      {
        value: "auto",
        label: "Auto",
        description: "Uses the active saved session only when the cookie source is Manual; otherwise the configured Command Code API key or browser cookies.",
      },
      {
        value: "oauth",
        label: "API",
        description: "Uses the configured Command Code API key only; browser cookies are never read.",
      },
      {
        value: "web",
        label: "Browser cookies",
        description: "Uses the commandcode.ai browser session or manual cookie header only.",
      },
    ],
    hideCookieSourceValues: ["oauth"],
  },
  // Upstream #5588: a saved manual cookie keeps Web in Auto; otherwise the API key wins, then browser cookies.
  sakana: {
    options: [
      {
        value: "auto",
        label: "Auto",
        description: "Uses a saved cookie header when there is one; otherwise the Sakana API key, then the browser session.",
        descriptionKey: "UsageSourceSakanaAutoDesc",
      },
      {
        value: "oauth",
        label: "API",
        description: "Uses the configured Sakana API key only; browser cookies are never read.",
        descriptionKey: "UsageSourceSakanaApiDesc",
      },
      {
        value: "web",
        label: "Browser cookies",
        labelKey: "ProviderMiMoBrowserCookies",
        description: "Uses the console.sakana.ai browser session or manual cookie header only.",
        descriptionKey: "UsageSourceSakanaWebDesc",
      },
    ],
    hideCookieSourceValues: ["oauth"],
  },
  mistral: {
    options: [
      {
        value: "auto",
        label: "Auto",
        description: "Uses the Mistral Admin session first because it includes spend; if it fails, the Mistral API key. A selected cookie account never uses the key.",
        descriptionKey: "UsageSourceMistralAutoDesc",
      },
      {
        value: "oauth",
        label: "API",
        description: "Uses the configured Mistral API key only, for allowances without spend; browser cookies are never read.",
        descriptionKey: "UsageSourceMistralApiDesc",
      },
      {
        value: "web",
        label: "Browser cookies",
        labelKey: "ProviderMiMoBrowserCookies",
        description: "Uses the admin.mistral.ai browser session or manual cookie header only.",
        descriptionKey: "UsageSourceMistralWebDesc",
      },
    ],
    hideCookieSourceValues: ["oauth"],
  },
};

export function usageSourcePolicy(providerId: string): UsageSourcePolicy | null {
  return POLICIES[providerId] ?? null;
}

export function shouldShowCookieSource(
  providerId: string,
  usageSource: string | null | undefined,
): boolean {
  const hiddenValues = usageSourcePolicy(providerId)?.hideCookieSourceValues;
  return !hiddenValues?.includes(usageSource ?? "auto");
}
