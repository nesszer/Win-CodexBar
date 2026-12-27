//! Provider sidebar icons: Tauri's PROVIDER_ICON_REGISTRY (providerIcons.ts),
//! resolved per cli name at generation time. Generated; regenerate, don't edit.

/// The embedded svg path and fallback letter for a provider cli name.
pub fn icon(cli: &str) -> (Option<&'static str>, &'static str) {
    match cli {
        "codex" => (Some("provider-icons/codex.svg"), "◆"),
        "claude" => (Some("provider-icons/claude.svg"), "◈"),
        "pi" => (Some("provider-icons/pi.svg"), "P"),
        "cursor" => (Some("provider-icons/cursor.svg"), "▸"),
        "factory" => (Some("provider-icons/factory.svg"), "◎"),
        "gemini" => (Some("provider-icons/gemini.svg"), "✦"),
        "antigravity" => (Some("provider-icons/antigravity.svg"), "◉"),
        "copilot" => (Some("provider-icons/copilot.svg"), "⬡"),
        "zai" => (Some("provider-icons/zai.svg"), "Z"),
        "minimax" => (Some("provider-icons/minimax.svg"), "M"),
        "kiro" => (Some("provider-icons/kiro.svg"), "K"),
        "vertexai" => (Some("provider-icons/vertexai.svg"), "△"),
        "augment" => (Some("provider-icons/augment.svg"), "A"),
        "opencode" => (Some("provider-icons/opencode.svg"), "○"),
        "kimi" => (Some("provider-icons/kimi.svg"), "☽"),
        "kimik2" => (Some("provider-icons/kimi.svg"), "☽"),
        "amp" => (Some("provider-icons/amp.svg"), "⚡"),
        "warp" => (Some("provider-icons/warp.svg"), "W"),
        "ollama" => (Some("provider-icons/ollama.svg"), "○"),
        "azureopenai" => (None, "A"),
        "t3chat" => (Some("provider-icons/t3chat.svg"), "T"),
        "openrouter" => (Some("provider-icons/openrouter.svg"), "R"),
        "jetbrains" => (Some("provider-icons/jetbrains.svg"), "J"),
        "alibaba" => (Some("provider-icons/alibaba.svg"), "阿"),
        "nanogpt" => (None, "N"),
        "infini" => (None, "I"),
        "perplexity" => (Some("provider-icons/perplexity.svg"), "P"),
        "abacus" => (Some("provider-icons/abacus.svg"), "A"),
        "mistral" => (Some("provider-icons/mistral.svg"), "M"),
        "opencodego" => (Some("provider-icons/opencodego.svg"), "○"),
        "kilo" => (Some("provider-icons/kilo.svg"), "K"),
        "bedrock" => (Some("provider-icons/bedrock.svg"), "B"),
        "codebuff" => (Some("provider-icons/codebuff.svg"), "B"),
        "coderabbit" => (Some("provider-icons/coderabbit.svg"), "C"),
        "deepseek" => (Some("provider-icons/deepseek.svg"), "D"),
        "deepinfra" => (Some("provider-icons/deepinfra.svg"), "D"),
        "aiand" => (Some("provider-icons/aiand.svg"), "&"),
        "windsurf" => (Some("provider-icons/windsurf.svg"), "W"),
        "manus" => (Some("provider-icons/manus.svg"), "M"),
        "mimo" => (Some("provider-icons/mimo.svg"), "M"),
        "doubao" => (Some("provider-icons/doubao.svg"), "D"),
        "commandcode" => (Some("provider-icons/commandcode.svg"), "C"),
        "stepfun" => (Some("provider-icons/stepfun.svg"), "S"),
        "venice" => (Some("provider-icons/venice.svg"), "V"),
        "openaiapi" => (None, "O"),
        "grok" => (Some("provider-icons/grok.svg"), "G"),
        "elevenlabs" => (Some("provider-icons/elevenlabs.svg"), "E"),
        "deepgram" => (Some("provider-icons/deepgram.svg"), "D"),
        "groq" => (Some("provider-icons/groq.svg"), "G"),
        "huggingface" => (Some("provider-icons/huggingface.svg"), "H"),
        "helmcode" => (None, "H"),
        "v0" => (None, "V"),
        "tinyapi" => (Some("provider-icons/tinyapi.svg"), "T"),
        "typesafe" => (None, "T"),
        "llmproxy" => (Some("provider-icons/llmproxy.svg"), "L"),
        "chutes" => (None, "C"),
        "litellm" => (None, "L"),
        "poe" => (None, "P"),
        "devin" => (Some("provider-icons/devin.svg"), "D"),
        "zed" => (None, "Z"),
        "qoder" => (Some("provider-icons/qoder.svg"), "Q"),
        "codebuddy" => (None, "C"),
        "sakana" => (Some("provider-icons/sakana.svg"), "S"),
        "sofya" => (Some("provider-icons/sofya.svg"), "S"),
        "sub2api" => (Some("provider-icons/sub2api.svg"), "S"),
        "wayfinder" => (None, "W"),
        "zenmux" => (Some("provider-icons/zenmux.svg"), "Z"),
        "clinepass" => (Some("provider-icons/clinepass.svg"), "C"),
        "longcat" => (Some("provider-icons/longcat.svg"), "L"),
        "neuralwatt" => (Some("provider-icons/neuralwatt.svg"), "N"),
        "zoommate" => (Some("provider-icons/zoommate.svg"), "Z"),
        "qwen-cloud" => (None, "Q"),
        "notion" => (Some("provider-icons/notion.svg"), "N"),
        "xai" => (Some("provider-icons/xai.svg"), "X"),
        "xapi" => (Some("provider-icons/xapi.svg"), "X"),
        "fireworks" => (Some("provider-icons/fireworks.svg"), "F"),
        "atlascloud" => (Some("provider-icons/atlascloud.svg"), "A"),
        "meta" => (Some("provider-icons/meta.svg"), "M"),
        "muse" => (Some("provider-icons/muse.svg"), "M"),
        "replicate" => (Some("provider-icons/replicate.svg"), "R"),
        "nous" => (Some("provider-icons/nous.svg"), "N"),
        "hyper" => (None, "H"),
        "gitkraken" => (None, "G"),
        "bifrost" => (None, "B"),
        "aixy" => (Some("provider-icons/aixy.svg"), "A"),
        "llmman" => (Some("provider-icons/llmman.svg"), "L"),
        "devpass" => (Some("provider-icons/devpass.svg"), "D"),
        "xkiro" => (Some("provider-icons/xkiro.svg"), "X"),
        "raycast" => (Some("provider-icons/raycast.svg"), "R"),
        "vercel" => (Some("provider-icons/vercel.svg"), "V"),
        "synthetic" => (Some("provider-icons/synthetic.svg"), "S"),
        "clawrouter" => (Some("provider-icons/clawrouter.svg"), "C"),
        "ibmbob" => (Some("provider-icons/ibmbob.svg"), "B"),
        "langdock" => (Some("provider-icons/langdock.svg"), "L"),
        "lithosai" => (Some("provider-icons/lithosai.svg"), "L"),
        "lumo" => (Some("provider-icons/lumo.svg"), "L"),
        "linkup" => (Some("provider-icons/linkup.svg"), "L"),
        "museai" => (Some("provider-icons/museai.svg"), "M"),
        "workbuddy" => (Some("provider-icons/workbuddy.svg"), "W"),
        "sailresearch" => (Some("provider-icons/sailresearch.svg"), "S"),
        "tavily" => (Some("provider-icons/tavily.svg"), "T"),
        "exa" => (Some("provider-icons/exa.svg"), "E"),
        "cosmic" => (Some("provider-icons/cosmic.svg"), "◆"),
        "aerostack" => (Some("provider-icons/aerostack.svg"), "◆"),
        "parallel" => (Some("provider-icons/parallel.svg"), "P"),
        "fal" => (Some("provider-icons/fal.svg"), "F"),
        "flora" => (Some("provider-icons/flora.svg"), "F"),
        "futureagi" => (Some("provider-icons/futureagi.svg"), "F"),
        "munito" => (Some("provider-icons/munito.svg"), "M"),
        "soniox" => (Some("provider-icons/soniox.svg"), "S"),
        "traecn" => (Some("provider-icons/traecn.svg"), "T"),
        "chatbox" => (Some("provider-icons/chatbox.svg"), "C"),
        "tripo" => (Some("provider-icons/tripo.svg"), "T"),
        "meshy" => (Some("provider-icons/meshy.svg"), "M"),
        "higgsfield" => (Some("provider-icons/higgsfield.svg"), "H"),
        "siliconflow" => (Some("provider-icons/siliconflow.svg"), "S"),
        "opendesign" => (Some("provider-icons/opendesign.svg"), "O"),
        "refuseless" => (None, "R"),
        _ => (None, "?"),
    }
}

/// AssetSource lookup for the files above.
pub fn load(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "provider-icons/abacus.svg" => include_bytes!("../assets/provider-icons/abacus.svg"),
        "provider-icons/aerostack.svg" => include_bytes!("../assets/provider-icons/aerostack.svg"),
        "provider-icons/aiand.svg" => include_bytes!("../assets/provider-icons/aiand.svg"),
        "provider-icons/aixy.svg" => include_bytes!("../assets/provider-icons/aixy.svg"),
        "provider-icons/alibaba.svg" => include_bytes!("../assets/provider-icons/alibaba.svg"),
        "provider-icons/amp.svg" => include_bytes!("../assets/provider-icons/amp.svg"),
        "provider-icons/antigravity.svg" => {
            include_bytes!("../assets/provider-icons/antigravity.svg")
        }
        "provider-icons/atlascloud.svg" => {
            include_bytes!("../assets/provider-icons/atlascloud.svg")
        }
        "provider-icons/augment.svg" => include_bytes!("../assets/provider-icons/augment.svg"),
        "provider-icons/bedrock.svg" => include_bytes!("../assets/provider-icons/bedrock.svg"),
        "provider-icons/chatbox.svg" => include_bytes!("../assets/provider-icons/chatbox.svg"),
        "provider-icons/claude.svg" => include_bytes!("../assets/provider-icons/claude.svg"),
        "provider-icons/clawrouter.svg" => {
            include_bytes!("../assets/provider-icons/clawrouter.svg")
        }
        "provider-icons/clinepass.svg" => include_bytes!("../assets/provider-icons/clinepass.svg"),
        "provider-icons/codebuff.svg" => include_bytes!("../assets/provider-icons/codebuff.svg"),
        "provider-icons/coderabbit.svg" => {
            include_bytes!("../assets/provider-icons/coderabbit.svg")
        }
        "provider-icons/codex.svg" => include_bytes!("../assets/provider-icons/codex.svg"),
        "provider-icons/commandcode.svg" => {
            include_bytes!("../assets/provider-icons/commandcode.svg")
        }
        "provider-icons/copilot.svg" => include_bytes!("../assets/provider-icons/copilot.svg"),
        "provider-icons/cosmic.svg" => include_bytes!("../assets/provider-icons/cosmic.svg"),
        "provider-icons/cursor.svg" => include_bytes!("../assets/provider-icons/cursor.svg"),
        "provider-icons/deepgram.svg" => include_bytes!("../assets/provider-icons/deepgram.svg"),
        "provider-icons/deepinfra.svg" => include_bytes!("../assets/provider-icons/deepinfra.svg"),
        "provider-icons/deepseek.svg" => include_bytes!("../assets/provider-icons/deepseek.svg"),
        "provider-icons/devin.svg" => include_bytes!("../assets/provider-icons/devin.svg"),
        "provider-icons/devpass.svg" => include_bytes!("../assets/provider-icons/devpass.svg"),
        "provider-icons/doubao.svg" => include_bytes!("../assets/provider-icons/doubao.svg"),
        "provider-icons/elevenlabs.svg" => {
            include_bytes!("../assets/provider-icons/elevenlabs.svg")
        }
        "provider-icons/exa.svg" => include_bytes!("../assets/provider-icons/exa.svg"),
        "provider-icons/factory.svg" => include_bytes!("../assets/provider-icons/factory.svg"),
        "provider-icons/fal.svg" => include_bytes!("../assets/provider-icons/fal.svg"),
        "provider-icons/fireworks.svg" => include_bytes!("../assets/provider-icons/fireworks.svg"),
        "provider-icons/flora.svg" => include_bytes!("../assets/provider-icons/flora.svg"),
        "provider-icons/futureagi.svg" => include_bytes!("../assets/provider-icons/futureagi.svg"),
        "provider-icons/higgsfield.svg" => {
            include_bytes!("../assets/provider-icons/higgsfield.svg")
        }
        "provider-icons/gemini.svg" => include_bytes!("../assets/provider-icons/gemini.svg"),
        "provider-icons/grok.svg" => include_bytes!("../assets/provider-icons/grok.svg"),
        "provider-icons/groq.svg" => include_bytes!("../assets/provider-icons/groq.svg"),
        "provider-icons/huggingface.svg" => {
            include_bytes!("../assets/provider-icons/huggingface.svg")
        }
        "provider-icons/ibmbob.svg" => include_bytes!("../assets/provider-icons/ibmbob.svg"),
        "provider-icons/jetbrains.svg" => include_bytes!("../assets/provider-icons/jetbrains.svg"),
        "provider-icons/kilo.svg" => include_bytes!("../assets/provider-icons/kilo.svg"),
        "provider-icons/kimi.svg" => include_bytes!("../assets/provider-icons/kimi.svg"),
        "provider-icons/kiro.svg" => include_bytes!("../assets/provider-icons/kiro.svg"),
        "provider-icons/langdock.svg" => include_bytes!("../assets/provider-icons/langdock.svg"),
        "provider-icons/linkup.svg" => include_bytes!("../assets/provider-icons/linkup.svg"),
        "provider-icons/lithosai.svg" => include_bytes!("../assets/provider-icons/lithosai.svg"),
        "provider-icons/lumo.svg" => include_bytes!("../assets/provider-icons/lumo.svg"),
        "provider-icons/llmman.svg" => include_bytes!("../assets/provider-icons/llmman.svg"),
        "provider-icons/llmproxy.svg" => include_bytes!("../assets/provider-icons/llmproxy.svg"),
        "provider-icons/longcat.svg" => include_bytes!("../assets/provider-icons/longcat.svg"),
        "provider-icons/manus.svg" => include_bytes!("../assets/provider-icons/manus.svg"),
        "provider-icons/meshy.svg" => include_bytes!("../assets/provider-icons/meshy.svg"),
        "provider-icons/meta.svg" => include_bytes!("../assets/provider-icons/meta.svg"),
        "provider-icons/mimo.svg" => include_bytes!("../assets/provider-icons/mimo.svg"),
        "provider-icons/minimax.svg" => include_bytes!("../assets/provider-icons/minimax.svg"),
        "provider-icons/mistral.svg" => include_bytes!("../assets/provider-icons/mistral.svg"),
        "provider-icons/munito.svg" => include_bytes!("../assets/provider-icons/munito.svg"),
        "provider-icons/muse.svg" => include_bytes!("../assets/provider-icons/muse.svg"),
        "provider-icons/museai.svg" => include_bytes!("../assets/provider-icons/museai.svg"),
        "provider-icons/neuralwatt.svg" => {
            include_bytes!("../assets/provider-icons/neuralwatt.svg")
        }
        "provider-icons/notion.svg" => include_bytes!("../assets/provider-icons/notion.svg"),
        "provider-icons/nous.svg" => include_bytes!("../assets/provider-icons/nous.svg"),
        "provider-icons/ollama.svg" => include_bytes!("../assets/provider-icons/ollama.svg"),
        "provider-icons/opencode.svg" => include_bytes!("../assets/provider-icons/opencode.svg"),
        "provider-icons/opencodego.svg" => {
            include_bytes!("../assets/provider-icons/opencodego.svg")
        }
        "provider-icons/opendesign.svg" => {
            include_bytes!("../assets/provider-icons/opendesign.svg")
        }
        "provider-icons/openrouter.svg" => {
            include_bytes!("../assets/provider-icons/openrouter.svg")
        }
        "provider-icons/parallel.svg" => include_bytes!("../assets/provider-icons/parallel.svg"),
        "provider-icons/perplexity.svg" => {
            include_bytes!("../assets/provider-icons/perplexity.svg")
        }
        "provider-icons/pi.svg" => include_bytes!("../assets/provider-icons/pi.svg"),
        "provider-icons/qoder.svg" => include_bytes!("../assets/provider-icons/qoder.svg"),
        "provider-icons/raycast.svg" => include_bytes!("../assets/provider-icons/raycast.svg"),
        "provider-icons/replicate.svg" => include_bytes!("../assets/provider-icons/replicate.svg"),
        "provider-icons/sailresearch.svg" => {
            include_bytes!("../assets/provider-icons/sailresearch.svg")
        }
        "provider-icons/sakana.svg" => include_bytes!("../assets/provider-icons/sakana.svg"),
        "provider-icons/siliconflow.svg" => {
            include_bytes!("../assets/provider-icons/siliconflow.svg")
        }
        "provider-icons/sofya.svg" => include_bytes!("../assets/provider-icons/sofya.svg"),
        "provider-icons/soniox.svg" => include_bytes!("../assets/provider-icons/soniox.svg"),
        "provider-icons/stepfun.svg" => include_bytes!("../assets/provider-icons/stepfun.svg"),
        "provider-icons/sub2api.svg" => include_bytes!("../assets/provider-icons/sub2api.svg"),
        "provider-icons/synthetic.svg" => include_bytes!("../assets/provider-icons/synthetic.svg"),
        "provider-icons/t3chat.svg" => include_bytes!("../assets/provider-icons/t3chat.svg"),
        "provider-icons/tavily.svg" => include_bytes!("../assets/provider-icons/tavily.svg"),
        "provider-icons/tinyapi.svg" => include_bytes!("../assets/provider-icons/tinyapi.svg"),
        "provider-icons/traecn.svg" => include_bytes!("../assets/provider-icons/traecn.svg"),
        "provider-icons/tripo.svg" => include_bytes!("../assets/provider-icons/tripo.svg"),
        "provider-icons/venice.svg" => include_bytes!("../assets/provider-icons/venice.svg"),
        "provider-icons/vercel.svg" => include_bytes!("../assets/provider-icons/vercel.svg"),
        "provider-icons/vertexai.svg" => include_bytes!("../assets/provider-icons/vertexai.svg"),
        "provider-icons/warp.svg" => include_bytes!("../assets/provider-icons/warp.svg"),
        "provider-icons/windsurf.svg" => include_bytes!("../assets/provider-icons/windsurf.svg"),
        "provider-icons/workbuddy.svg" => include_bytes!("../assets/provider-icons/workbuddy.svg"),
        "provider-icons/xai.svg" => include_bytes!("../assets/provider-icons/xai.svg"),
        "provider-icons/xapi.svg" => include_bytes!("../assets/provider-icons/xapi.svg"),
        "provider-icons/xkiro.svg" => include_bytes!("../assets/provider-icons/xkiro.svg"),
        "provider-icons/zai.svg" => include_bytes!("../assets/provider-icons/zai.svg"),
        "provider-icons/zenmux.svg" => include_bytes!("../assets/provider-icons/zenmux.svg"),
        "provider-icons/zoommate.svg" => include_bytes!("../assets/provider-icons/zoommate.svg"),
        _ => return None,
    })
}
