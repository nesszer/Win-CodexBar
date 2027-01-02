//! Provider-owned values that core and settings read: endpoint policies, ID
//! shapes, regions, env var names, pace and limit-reset declarations, named
//! extra metrics, cookie sign-in specs and defaults. It imports neither the providers nor the
//! settings modules, so every layer can read it.

pub mod alibaba_region;
pub mod claude_swap_source;
pub mod cookie_sign_in;
pub mod defaults;
pub mod endpoint_policy;
pub mod extra_metrics;
pub mod flora;
pub mod limit_reset;
pub mod litellm_endpoint;
pub mod llmman_endpoint;
pub mod minimax_region;
pub mod pace;
pub mod sub2api_endpoint;
pub mod vercel;
