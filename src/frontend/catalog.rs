//! Known n8n node types and the version ranges the compiler intends to support.
//! The authoritative list of *implemented* converters lives in the backend registry
//! (Phase 5); this catalog drives frontend compatibility diagnostics.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// In the priority converter set.
    Planned,
    /// Recognised integration, converter scheduled after the priority set.
    Later,
}

pub struct NodeSpec {
    pub short_type: &'static str,
    pub min_version: f64,
    pub max_version: f64,
    pub support: Support,
    pub loop_capable: bool,
}

const fn s(short_type: &'static str, min_version: f64, max_version: f64, support: Support) -> NodeSpec {
    NodeSpec { short_type, min_version, max_version, support, loop_capable: false }
}

pub static CATALOG: &[NodeSpec] = &[
    s("manualTrigger", 1.0, 1.0, Support::Planned),
    s("webhook", 1.0, 2.3, Support::Planned),
    s("scheduleTrigger", 1.0, 1.4, Support::Planned),
    s("httpRequest", 1.0, 4.5, Support::Planned),
    s("if", 1.0, 2.4, Support::Planned),
    s("switch", 1.0, 3.5, Support::Planned),
    s("set", 1.0, 3.5, Support::Planned),
    s("code", 1.0, 2.0, Support::Planned),
    s("merge", 1.0, 3.3, Support::Planned),
    s("stopAndError", 1.0, 1.0, Support::Planned),
    NodeSpec { short_type: "splitInBatches", min_version: 1.0, max_version: 3.0, support: Support::Planned, loop_capable: true },
    s("splitOut", 1.0, 1.1, Support::Planned),
    s("aggregate", 1.0, 1.0, Support::Planned),
    s("limit", 1.0, 1.0, Support::Planned),
    s("sort", 1.0, 1.0, Support::Planned),
    s("removeDuplicates", 1.0, 2.0, Support::Planned),
    s("summarize", 1.0, 1.1, Support::Planned),
    s("extractFromFile", 1.0, 1.2, Support::Planned),
    s("convertToFile", 1.0, 1.2, Support::Planned),
    s("html", 1.0, 1.3, Support::Planned),
    s("filter", 1.0, 2.4, Support::Planned),
    s("wait", 1.0, 1.3, Support::Planned),
    s("noOp", 1.0, 1.0, Support::Planned),
    s("respondToWebhook", 1.0, 1.5, Support::Planned),
    s("postgres", 1.0, 2.5, Support::Later),
    s("mySql", 1.0, 2.4, Support::Later),
    s("slack", 1.0, 2.7, Support::Planned),
    s("emailSend", 1.0, 2.1, Support::Planned),
    s("googleSheets", 1.0, 4.7, Support::Planned),
    s("googleDrive", 1.0, 3.0, Support::Planned),
    s("gmail", 1.0, 2.2, Support::Planned),
    s("telegram", 1.0, 1.2, Support::Planned),
];

/// AI nodes (`@n8n/n8n-nodes-langchain`). The generated program calls the model provider's
/// API at runtime, exactly as the n8n workflow does; the compiler itself uses no AI.
pub static AI_CATALOG: &[NodeSpec] = &[
    s("agent", 1.6, 3.1, Support::Planned),
    s("chainLlm", 1.3, 1.9, Support::Planned),
    s("chatTrigger", 1.0, 1.5, Support::Planned),
    s("openAi", 1.0, 2.3, Support::Planned),
    s("informationExtractor", 1.0, 1.2, Support::Planned),
    s("textClassifier", 1.0, 1.1, Support::Planned),
    s("sentimentAnalysis", 1.0, 1.1, Support::Planned),
    s("lmChatOpenAi", 1.0, 1.3, Support::Planned),
    s("lmChatAzureOpenAi", 1.0, 1.1, Support::Planned),
    s("lmChatOpenRouter", 1.0, 1.0, Support::Planned),
    s("lmChatGroq", 1.0, 1.0, Support::Planned),
    s("lmChatDeepSeek", 1.0, 1.1, Support::Planned),
    s("lmChatMistralCloud", 1.0, 1.0, Support::Planned),
    s("lmChatXAiGrok", 1.0, 1.0, Support::Planned),
    s("lmChatOllama", 1.0, 1.0, Support::Planned),
    s("lmChatAnthropic", 1.0, 1.6, Support::Planned),
    s("lmChatGoogleGemini", 1.0, 1.2, Support::Planned),
    s("memoryBufferWindow", 1.0, 1.4, Support::Planned),
    s("outputParserStructured", 1.0, 1.3, Support::Planned),
    s("outputParserItemList", 1.0, 1.0, Support::Planned),
    s("outputParserAutofixing", 1.0, 1.0, Support::Planned),
    s("toolCalculator", 1.0, 1.0, Support::Planned),
    s("toolThink", 1.0, 1.1, Support::Planned),
    s("toolWikipedia", 1.0, 1.0, Support::Planned),
];

pub const AI_PACKAGE: &str = "@n8n/n8n-nodes-langchain";

pub fn lookup(node_type: &str) -> Option<&'static NodeSpec> {
    let (pkg, short) = node_type.rsplit_once('.').unwrap_or(("", node_type));
    match pkg {
        "" | "n8n-nodes-base" => CATALOG.iter().find(|s| s.short_type == short),
        AI_PACKAGE => AI_CATALOG.iter().find(|s| s.short_type == short),
        _ => None,
    }
}
