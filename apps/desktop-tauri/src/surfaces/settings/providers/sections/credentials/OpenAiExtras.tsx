import { useEffect, useId, useRef, useState } from "react";
import type { LocaleKey } from "../../../../../i18n/keys";
import {
  getProviderWorkspaceId,
  setProviderWorkspaceId,
} from "../../../../../lib/tauri";

/** Fired on `window` after a workspace ID is saved; `detail` is the provider id. */
export const PROVIDER_WORKSPACE_ID_SAVED_EVENT = "codexbar:provider-workspace-id-saved";

interface Props {
  providerId?: string;
  t: (key: LocaleKey) => string;
}

/**
 * Workspace, organization or base-URL field for API providers that need one
 * next to their key (OpenAI API project ID, LiteLLM base URL, and so on).
 * Renders nothing for other providers.
 */
export function OpenAiExtras({ providerId = "openaiapi", t }: Props) {
  const [projectId, setProjectId] = useState("");
  const [savedProjectId, setSavedProjectId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const errorId = useId();
  const editGeneration = useRef(0);
  const config = extraConfig(providerId, t);

  useEffect(() => {
    if (!WORKSPACE_EXTRA_IDS[providerId]) return;
    let cancelled = false;
    void getProviderWorkspaceId(providerId)
      .then((value) => {
        if (!cancelled) {
          setProjectId(value ?? "");
          setSavedProjectId(value ?? "");
        }
      })
      .catch((e) => {
        if (!cancelled) setError(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [providerId]);

  const saveProjectId = async () => {
    setBusy(true);
    setError(null);
    const generation = editGeneration.current;
    try {
      const next = projectId.trim();
      await setProviderWorkspaceId(providerId, next);
      setSavedProjectId(next);
      window.dispatchEvent(
        new CustomEvent<string>(PROVIDER_WORKSPACE_ID_SAVED_EVENT, { detail: providerId }),
      );
    } catch (e) {
      // An edit made while the save ran makes its error stale.
      if (editGeneration.current === generation) setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (config) {
    return (
      <section className="provider-detail-section">
        <h4>{config.title}</h4>
        <label className="provider-detail-field">
          <span className="provider-detail-field__label">
            {config.label}
          </span>
          <input
            className="provider-detail-field__input"
            value={projectId}
            placeholder={config.placeholder}
            spellCheck={false}
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? errorId : undefined}
            onChange={(event) => {
              editGeneration.current += 1;
              setProjectId(event.target.value);
              setError(null);
            }}
          />
        </label>
        <div className="provider-detail-helper">
          {config.help}
        </div>
        <div className="provider-detail-actions">
          <button
            type="button"
            className="credential-btn credential-btn--primary"
            disabled={busy || projectId.trim() === savedProjectId}
            onClick={saveProjectId}
          >
            {t("Save")}
          </button>
        </div>
        {error && (
          <div id={errorId} className="provider-detail-error">
            {error}
          </div>
        )}
      </section>
    );
  }

  return null;
}

/** Providers that show a workspace, organization or base-URL field next to their key. */
export function hasWorkspaceExtra(providerId: string): boolean {
  return WORKSPACE_EXTRA_IDS[providerId] === true;
}

const WORKSPACE_EXTRA_IDS: Record<string, true> = {
  openaiapi: true,
  litellm: true,
  llmman: true,
  devin: true,
  opencodego: true,
  zed: true,
  sub2api: true,
  llmproxy: true,
  xai: true,
  fireworks: true,
  gitkraken: true,
  exa: true,
  cosmic: true,
  flora: true,
  vercel: true,
};

function extraConfig(providerId: string, t: Props["t"]) {
  switch (providerId) {
    case "openaiapi":
      return {
        title: t("OpenAiAdminApiTitle"),
        label: t("OpenAiProjectIdLabel"),
        placeholder: t("OpenAiProjectIdPlaceholder"),
        help: t("OpenAiProjectIdHelp"),
      };
    case "litellm":
      return {
        title: t("LiteLlmApiTitle"),
        label: t("LiteLlmBaseUrlLabel"),
        placeholder: t("LiteLlmBaseUrlPlaceholder"),
        help: t("LiteLlmBaseUrlHelp"),
      };
    case "llmman":
      return {
        title: t("LLMManApiTitle"),
        label: t("LLMManBaseUrlLabel"),
        placeholder: t("LLMManBaseUrlPlaceholder"),
        help: t("LLMManBaseUrlHelp"),
      };
    case "devin":
      return {
        title: t("DevinApiTitle"),
        label: t("DevinOrganizationLabel"),
        placeholder: t("DevinOrganizationPlaceholder"),
        help: t("DevinOrganizationHelp"),
      };
    case "opencodego":
      return {
        title: t("OpenCodeGoWorkspaceTitle"),
        label: t("OpenCodeGoWorkspaceLabel"),
        placeholder: "wrk_...",
        help: t("OpenCodeGoWorkspaceHelp"),
      };
    case "zed":
      return {
        title: t("ZedApiTitle"),
        label: t("ZedApiUrlLabel"),
        placeholder: t("ZedApiUrlPlaceholder"),
        help: t("ZedApiUrlHelp"),
      };
    case "sub2api":
      return {
        title: t("Sub2ApiTitle"),
        label: t("Sub2ApiBaseUrlLabel"),
        placeholder: t("Sub2ApiBaseUrlPlaceholder"),
        help: t("Sub2ApiBaseUrlHelp"),
      };
    case "llmproxy":
      return {
        title: t("LlmProxyTitle"),
        label: t("LlmProxyBaseUrlLabel"),
        placeholder: t("LlmProxyBaseUrlPlaceholder"),
        help: t("LlmProxyBaseUrlHelp"),
      };
    case "xai":
      return {
        title: t("XaiTeamTitle"),
        label: t("XaiTeamIdLabel"),
        placeholder: "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx",
        help: t("XaiTeamIdHelp"),
      };
    case "fireworks":
      return {
        title: t("FireworksAccountTitle"),
        label: t("FireworksAccountSlugLabel"),
        placeholder: "your-account-slug",
        help: t("FireworksAccountHelp"),
      };
    case "gitkraken":
      return {
        title: t("GitKrakenOrgTitle"),
        label: t("GitKrakenOrgIdLabel"),
        placeholder: "organization-id",
        help: t("GitKrakenOrgHelp"),
      };
    case "exa":
      return {
        title: t("ExaApiTitle"),
        label: t("ExaApiKeyIdLabel"),
        placeholder: t("ExaApiKeyIdPlaceholder"),
        help: t("ExaApiKeyIdHelp"),
      };
    case "cosmic":
      return {
        title: t("CosmicProjectIdTitle"),
        label: t("CosmicProjectIdLabel"),
        placeholder: t("CosmicProjectIdPlaceholder"),
        help: t("CosmicProjectIdHelp"),
      };
    case "vercel":
      return {
        title: t("VercelTeamTitle"),
        label: t("VercelTeamIdLabel"),
        placeholder: "team_...",
        help: t("VercelTeamIdHelp"),
      };
    case "flora":
      return {
        title: t("FloraWorkspaceTitle"),
        label: t("FloraWorkspaceIdLabel"),
        placeholder: "ws_…",
        help: t("FloraWorkspaceHelp"),
      };
    default:
      return null;
  }
}
