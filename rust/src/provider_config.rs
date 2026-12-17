//! Provider-owned values that settings reads: endpoint policies, ID shapes, regions, env var names and defaults. Kept below providers and settings so neither depends on the other.

pub mod alibaba_region;
pub mod claude_swap_source;
pub mod defaults;
pub mod endpoint_policy;
pub mod flora;
pub mod litellm_endpoint;
pub mod llmman_endpoint;
pub mod minimax_region;
pub mod sub2api_endpoint;
pub mod vercel;
