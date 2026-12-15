//! Node converter registry. Each converter declares the IR operation and the n8n type
//! versions it supports, the Python packages it needs, compile-time checks of constant
//! parameters, and how to emit the body of the node's `run()` function.
//!
//! Adding a node: implement its behaviour in `runtime_py/runtime/nodes/`, add an entry here.

use super::py::{self, mcall, name, Py, Stmt};
use crate::ir::{IrNode, IrValue};
use serde_json::Value;

pub struct Converter {
    pub op: &'static str,
    /// Inclusive range of supported n8n `typeVersion`s.
    pub versions: (f64, f64),
    /// Runtime node module (`runtime/nodes/<module>.py`) and function.
    pub module: &'static str,
    pub func: &'static str,
    /// Python distribution packages required (pip names).
    pub packages: &'static [&'static str],
    /// Extra positional arguments after `version`.
    pub extra: fn(&IrNode) -> Vec<Py>,
    /// Compile-time checks on constant parameters; an `Err` makes the node unsupported.
    pub check: fn(&IrNode) -> Result<(), String>,
}

fn none(_: &IrNode) -> Vec<Py> {
    vec![]
}
fn n_outputs(n: &IrNode) -> Vec<Py> {
    vec![Py::Int(n.outputs.iter().filter(|o| *o != "error").count() as i64)]
}
fn ok(_: &IrNode) -> Result<(), String> {
    Ok(())
}

/// Constant string parameter at a dotted path (None when absent or not constant).
pub fn const_str<'a>(n: &'a IrNode, path: &str) -> Option<&'a str> {
    let mut parts = path.split('.');
    let mut cur = n.param(parts.next()?)?;
    for p in parts {
        cur = match cur {
            IrValue::Map { entries } => &entries.iter().find(|e| e.name == p)?.value,
            _ => return None,
        };
    }
    match cur {
        IrValue::Const { v: Value::String(s) } => Some(s),
        _ => None,
    }
}

fn one_of(n: &IrNode, path: &str, default: &str, allowed: &[&str], what: &str) -> Result<(), String> {
    match n.param(path.split('.').next().unwrap_or(path)) {
        None => {
            if allowed.contains(&default) {
                Ok(())
            } else {
                Err(format!("{what} '{default}' is not supported"))
            }
        }
        Some(_) => match const_str(n, path) {
            Some(v) if allowed.contains(&v) => Ok(()),
            Some(v) => Err(format!("{what} '{v}' is not supported")),
            None => Ok(()), // computed at runtime; checked there
        },
    }
}

fn check_http(n: &IrNode) -> Result<(), String> {
    // 4.5 adds n8n NodeApiError-formatted `details` to error items; not reproduced.
    if n.source.type_version >= 4.5 && n.error_policy != crate::frontend::ast::OnError::StopWorkflow {
        return Err("HTTP Request 4.5 'continue on error' items carry n8n's formatted error details, which are not implemented".into());
    }
    one_of(n, "authentication", "none", &["none", "genericCredentialType", "predefinedCredentialType"], "authentication")?;
    if const_str(n, "authentication") == Some("predefinedCredentialType") {
        predefined_auth_kind(n)?;
    }
    if const_str(n, "authentication") == Some("genericCredentialType") {
        one_of(n, "genericAuthType", "", &["httpHeaderAuth", "httpBasicAuth", "httpQueryAuth", "httpBearerAuth"], "generic auth type")?;
    }
    one_of(n, "contentType", "json", &["json", "form-urlencoded", "raw"], "body content type")
}
fn check_merge(n: &IrNode) -> Result<(), String> {
    let v = n.source.type_version;
    if v >= 3.0 {
        one_of(n, "mode", "append", &["append", "combine", "combineByPosition", "combineByFields", "chooseBranch"], "Merge mode")?;
    } else {
        // Merge v2 / v2.1
        one_of(n, "mode", "append", &["append", "combine", "chooseBranch"], "Merge mode")?;
        one_of(n, "combinationMode", "mergeByFields", &["mergeByFields", "mergeByPosition", "multiplex"], "Merge combination mode")?;
        one_of(n, "chooseBranchMode", "waitForBoth", &["waitForBoth"], "Merge choose-branch mode")?;
    }
    one_of(n, "joinMode", "keepMatches", &["keepMatches"], "Merge join mode")?;
    one_of(n, "outputDataFrom", "both", &["both"], "Merge output")
}
fn check_merge_v1(n: &IrNode) -> Result<(), String> {
    one_of(
        n,
        "mode",
        "append",
        &["append", "passThrough", "wait", "multiplex", "mergeByIndex", "mergeByKey", "keepKeyMatches", "removeKeyMatches"],
        "Merge v1 mode",
    )?;
    one_of(n, "join", "left", &["inner", "left", "outer"], "Merge v1 join")?;
    one_of(n, "overwrite", "always", &["always", "blank", "undefined"], "Merge v1 overwrite")
}
fn check_switch_v1(n: &IrNode) -> Result<(), String> {
    one_of(n, "mode", "rules", &["rules", "expression"], "Switch mode")?;
    one_of(n, "dataType", "number", &["number", "string", "boolean", "dateTime"], "Switch data type")
}
fn check_stop(n: &IrNode) -> Result<(), String> {
    one_of(n, "errorType", "errorMessage", &["errorMessage", "errorObject"], "Stop and Error type")
}

/// Generic HTTP credential types n8n defines with a fixed `authenticate` rule.
pub const HTTP_AUTH_TYPES: &[&str] = &["httpHeaderAuth", "httpBasicAuth", "httpQueryAuth", "httpBearerAuth"];

/// Auth kind for `predefinedCredentialType`: the `nodeCredentialType` parameter, else the
/// type of the single attached credential. Only the generic HTTP types are supported.
pub fn predefined_auth_kind(n: &IrNode) -> Result<String, String> {
    let kind = match const_str(n, "nodeCredentialType") {
        Some(k) => k.to_string(),
        None if n.param("nodeCredentialType").is_some() => return Err("nodeCredentialType must be a constant".into()),
        None => {
            let prefix: Vec<&str> = n.credentials.iter().filter_map(|c| c.strip_prefix("CRED_")).collect();
            let found: Vec<&&str> =
                HTTP_AUTH_TYPES.iter().filter(|t| prefix.iter().any(|p| p.starts_with(&format!("{}_", t.to_ascii_uppercase())))).collect();
            match found.as_slice() {
                [one] => one.to_string(),
                _ => return Err("predefined credential type could not be determined (no nodeCredentialType)".into()),
            }
        }
    };
    if HTTP_AUTH_TYPES.contains(&kind.as_str()) {
        Ok(kind)
    } else {
        Err(format!("predefined credential type '{kind}' is not supported (only {})", HTTP_AUTH_TYPES.join(", ")))
    }
}
fn http_extra(n: &IrNode) -> Vec<Py> {
    match predefined_auth_kind(n) {
        Ok(k) if const_str(n, "authentication") == Some("predefinedCredentialType") => vec![py::s(&k)],
        _ => vec![],
    }
}
fn check_wait(n: &IrNode) -> Result<(), String> {
    one_of(n, "resume", "timeInterval", &["timeInterval", "specificTime"], "Wait resume mode")
}
fn check_switch(n: &IrNode) -> Result<(), String> {
    one_of(n, "mode", "rules", &["rules", "expression"], "Switch mode")
}
fn check_set(n: &IrNode) -> Result<(), String> {
    if n.source.type_version >= 3.0 {
        one_of(n, "mode", "manual", &["manual", "raw"], "Edit Fields mode")?;
    }
    Ok(())
}
fn check_webhook(n: &IrNode) -> Result<(), String> {
    // The generated server does not authenticate callers: refuse rather than expose the endpoint.
    one_of(n, "authentication", "none", &["none"], "Webhook authentication")?;
    // "streaming" sends chunks while the workflow runs: not implemented.
    one_of(n, "responseMode", "onReceived", &["onReceived", "lastNode", "responseNode"], "Webhook response mode")?;
    match n.param("path") {
        Some(IrValue::Const { v: Value::String(_) }) => Ok(()),
        _ => Err("Webhook path must be a constant".into()),
    }
}
fn check_schedule(n: &IrNode) -> Result<(), String> {
    match n.param("rule") {
        None => {}
        Some(v) if is_const(v) => {}
        _ => return Err("Schedule rule must be constant".into()),
    }
    // 1.4 node settings: only n8n's default ("don't run missed executions", instance grace) is reproduced.
    one_of(n, "misfirePolicy", "skip", &["skip"], "Schedule misfire policy")?;
    if n.param("misfireGraceSeconds").and_then(|v| v.as_const()).and_then(Value::as_f64).is_some_and(|g| g >= 1.0) {
        return Err("Schedule misfire grace period is not supported".into());
    }
    if n.source.type_version >= 1.3 {
        validate_intervals(n)?;
    }
    Ok(())
}

/// ScheduleTrigger 1.3+ `validateInterval` (n8n GenericFunctions.ts): n8n refuses to activate.
fn validate_intervals(n: &IrNode) -> Result<(), String> {
    let Some(rule) = n.param("rule") else { return Ok(()) };
    let Some(IrValue::List { items }) = rule.get("interval") else { return Ok(()) };
    for it in items {
        let field = it.get("field").and_then(|v| v.as_const()).and_then(Value::as_str).unwrap_or("days");
        let (key, lo, hi, what) = match field {
            "seconds" => ("secondsInterval", 1.0, 59.0, "Seconds must be in range 1-59"),
            "minutes" => ("minutesInterval", 1.0, 59.0, "Minutes must be in range 1-59"),
            "hours" => ("hoursInterval", 1.0, 23.0, "Hours must be in range 1-23"),
            "days" => ("daysInterval", 1.0, 31.0, "Days must be in range 1-31"),
            "months" => ("monthsInterval", 1.0, f64::MAX, "Months must be larger than 0"),
            _ => continue,
        };
        if let Some(v) = it.get(key).and_then(|v| v.as_const()).and_then(Value::as_f64) {
            if v < lo || v > hi {
                return Err(format!("Invalid interval: {what} (n8n refuses to activate this trigger)"));
            }
        }
    }
    Ok(())
}
fn check_code(n: &IrNode) -> Result<(), String> {
    one_of(n, "language", "javaScript", &["javaScript"], "Code language")?;
    one_of(n, "mode", "runOnceForAllItems", &["runOnceForAllItems", "runOnceForEachItem"], "Code mode")
}

fn check_agent(n: &IrNode) -> Result<(), String> {
    one_of(n, "agent", "toolsAgent", &["toolsAgent", "conversationalAgent", "openAiFunctionsAgent"], "AI Agent type")?;
    one_of(n, "promptType", "auto", &["auto", "define", "guardrails"], "prompt source")
}
fn check_chain(n: &IrNode) -> Result<(), String> {
    one_of(n, "promptType", "auto", &["auto", "define", "guardrails"], "prompt source")
}
fn check_sort(n: &IrNode) -> Result<(), String> {
    one_of(n, "type", "simple", &["simple", "random"], "Sort type")
}
fn check_extract(n: &IrNode) -> Result<(), String> {
    one_of(n, "operation", "csv", &["csv", "xlsx", "pdf", "text", "xml", "fromJson", "binaryToPropery"], "Extract from File operation")
}
fn check_convert(n: &IrNode) -> Result<(), String> {
    one_of(n, "operation", "csv", &["csv", "xlsx", "toJson", "toBinary", "toText"], "Convert to File operation")
}
fn check_html(n: &IrNode) -> Result<(), String> {
    one_of(n, "operation", "generateHtmlTemplate", &["generateHtmlTemplate", "extractHtmlContent", "convertToHtmlTable"], "HTML operation")
}
fn check_remove_duplicates(n: &IrNode) -> Result<(), String> {
    if n.source.type_version >= 2.0 {
        // "Remove items processed in previous executions" needs n8n's persistent deduplication store.
        one_of(n, "operation", "removeDuplicateInputItems", &["removeDuplicateInputItems"], "Remove Duplicates operation")?;
    }
    Ok(())
}
/// Ways a converted node's output is known to differ from n8n's. Listed in the report; any
/// entry keeps the migration from being reported as SUCCESS.
pub fn known_differences(n: &IrNode) -> Vec<String> {
    let mut out = vec![];
    let op = |default: &'static str| const_str(n, "operation").unwrap_or(default).to_string();
    match n.op.as_str() {
        "file.extract" => match op("csv").as_str() {
            "pdf" => out.push(
                "PDF text is read with pypdf, not Mozilla pdf.js as in n8n: line breaks and spacing can differ, \
                 'info' holds what pypdf reads and 'version' is \"pypdf\""
                    .into(),
            ),
            "xlsx" => out.push(
                "the spreadsheet is read with openpyxl, not SheetJS as in n8n: cell values are the same, but number \
                 formats and formula results can differ"
                    .into(),
            ),
            _ => {}
        },
        "file.convert" if matches!(op("csv").as_str(), "csv" | "xlsx") => out.push(
            "the file is written by the runtime, not SheetJS as in n8n: numbers in CSV are written in full \
             (SheetJS rounds to its 'General' format), and the bytes of an .xlsx file differ"
                .into(),
        ),
        "data.html" if op("generateHtmlTemplate") == "extractHtmlContent" && n.source.type_version >= 1.2 => {
            let text = match n.param("extractionValues").and_then(|v| v.get("values")) {
                Some(IrValue::List { items }) => items
                    .iter()
                    .any(|v| v.get("returnValue").and_then(|x| x.as_const()).and_then(|x| x.as_str()).unwrap_or("text") == "text"),
                Some(_) => true,
                None => false,
            };
            if text {
                out.push(
                    "'Text' values use the runtime's port of the html-to-text package: paragraphs, headings, links, \
                     images and lists match, but tables and rare formatting can differ"
                        .into(),
                );
            }
        }
        _ => {}
    }
    out
}

fn check_chat_trigger(n: &IrNode) -> Result<(), String> {
    // The generated chat endpoint does not authenticate users.
    one_of(n, "authentication", "none", &["none"], "Chat Trigger authentication")?;
    // Chat replies sent by Respond to Webhook / Respond to Chat nodes put the execution to wait.
    one_of(n, "options.responseMode", "lastNode", &["lastNode"], "Chat Trigger response mode")
}
fn check_respond(n: &IrNode) -> Result<(), String> {
    one_of(
        n,
        "respondWith",
        "firstIncomingItem",
        &["allIncomingItems", "firstIncomingItem", "json", "text", "binary", "redirect", "noData"],
        "Respond to Webhook 'Respond With'",
    )?;
    if n.param("options").and_then(|o| o.get("enableStreaming")).is_some_and(|v| v.as_const() == Some(&Value::Bool(true))) {
        return Err("Respond to Webhook streaming is not supported".into());
    }
    Ok(())
}
fn check_openai(n: &IrNode) -> Result<(), String> {
    one_of(n, "resource", "text", &["text"], "OpenAI resource")?;
    if n.source.type_version >= 2.0 {
        one_of(n, "operation", "response", &["response"], "OpenAI operation")
    } else {
        one_of(n, "operation", "message", &["message"], "OpenAI operation")
    }
}
/// Chat-model sub-nodes: the model must be explicit where n8n's default is not known here.
/// Service nodes: n8n defaults by node version, and the operations the runtime implements.
fn check_sheets(n: &IrNode) -> Result<(), String> {
    if n.source.type_version < 4.0 {
        return Err("Google Sheets versions before 4 (range-based API) are not supported".into());
    }
    one_of(n, "resource", "sheet", &["sheet"], "Google Sheets resource")?;
    one_of(n, "operation", "read", &["read", "append", "update", "appendOrUpdate", "delete", "clear"], "Google Sheets operation")
}
fn check_drive(n: &IrNode) -> Result<(), String> {
    if n.source.type_version < 3.0 {
        return Err("Google Drive versions before 3 are not supported".into());
    }
    let res = const_str(n, "resource").unwrap_or("file");
    match res {
        "file" => one_of(
            n,
            "operation",
            "upload",
            &["upload", "createFromText", "download", "deleteFile", "copy", "move", "share"],
            "Google Drive file operation",
        ),
        "folder" => one_of(n, "operation", "create", &["create"], "Google Drive folder operation"),
        other => Err(format!("Google Drive resource '{other}' is not supported")),
    }
}
fn check_gmail(n: &IrNode) -> Result<(), String> {
    if n.source.type_version < 2.0 {
        return Err("Gmail version 1 is not supported".into());
    }
    match const_str(n, "resource").unwrap_or("message") {
        "message" => one_of(
            n,
            "operation",
            "send",
            &["send", "reply", "addLabels", "removeLabels", "markAsRead", "markAsUnread", "delete"],
            "Gmail message operation",
        ),
        "thread" => one_of(n, "operation", "", &["addLabels", "removeLabels", "delete"], "Gmail thread operation"),
        "label" => one_of(n, "operation", "create", &["create"], "Gmail label operation"),
        other => Err(format!("Gmail resource '{other}' is not supported")),
    }
}
fn check_telegram(n: &IrNode) -> Result<(), String> {
    match const_str(n, "resource").unwrap_or("message") {
        "message" => one_of(
            n,
            "operation",
            "sendMessage",
            &[
                "sendMessage",
                "sendPhoto",
                "sendVideo",
                "sendAudio",
                "sendDocument",
                "sendAnimation",
                "sendSticker",
                "sendChatAction",
                "deleteMessage",
                "editMessageText",
            ],
            "Telegram message operation",
        ),
        "file" => one_of(n, "operation", "get", &["get"], "Telegram file operation"),
        "chat" => one_of(n, "operation", "get", &["get"], "Telegram chat operation"),
        other => Err(format!("Telegram resource '{other}' is not supported")),
    }
}
fn check_email(n: &IrNode) -> Result<(), String> {
    one_of(n, "operation", "send", &["send"], "Send Email operation")
}
fn check_slack(n: &IrNode) -> Result<(), String> {
    one_of(n, "resource", "message", &["message"], "Slack resource")?;
    one_of(n, "operation", "post", &["post"], "Slack operation")?;
    one_of(n, "messageType", "text", &["text"], "Slack message type")
}
fn check_model(n: &IrNode) -> Result<(), String> {
    let short = n.source.n8n_type.rsplit('.').next().unwrap_or("");
    let has_default = matches!(short, "lmChatOpenAi" | "lmChatGoogleGemini" | "lmChatDeepSeek")
        || (short == "lmChatAnthropic" && n.source.type_version >= 1.3);
    let p = if short == "lmChatGoogleGemini" { "modelName" } else { "model" };
    if !has_default && n.param(p).is_none() {
        return Err(format!("{short}: no model in the export (n8n's default for this version is not known to the compiler)"));
    }
    Ok(())
}
fn check_structured(n: &IrNode) -> Result<(), String> {
    one_of(n, "schemaType", "fromJson", &["fromJson", "manual"], "output parser schema type")
}
fn check_extractor(n: &IrNode) -> Result<(), String> {
    one_of(n, "schemaType", "fromAttributes", &["fromAttributes", "fromJson", "manual"], "schema type")
}

pub fn is_const(v: &IrValue) -> bool {
    match v {
        IrValue::Const { .. } => true,
        IrValue::List { items } => items.iter().all(is_const),
        IrValue::Map { entries } => entries.iter().all(|e| is_const(&e.value)),
        _ => false,
    }
}

pub static REGISTRY: &[Converter] = &[
    Converter { op: "trigger.manual", versions: (1.0, 1.0), module: "triggers", func: "", packages: &[], extra: none, check: ok },
    Converter {
        op: "trigger.webhook",
        versions: (1.0, 2.3),
        module: "triggers",
        func: "",
        packages: &["fastapi", "uvicorn"],
        extra: none,
        check: check_webhook,
    },
    Converter {
        op: "trigger.schedule",
        versions: (1.0, 1.4),
        module: "triggers",
        func: "",
        packages: &[],
        extra: none,
        check: check_schedule,
    },
    Converter {
        op: "http.request",
        versions: (3.0, 4.5),
        module: "http",
        func: "request",
        packages: &["httpx"],
        extra: http_extra,
        check: check_http,
    },
    Converter { op: "flow.if", versions: (1.0, 2.4), module: "flow", func: "if_", packages: &[], extra: none, check: ok },
    Converter {
        op: "flow.switch",
        versions: (1.0, 1.0),
        module: "flow",
        func: "switch_v1",
        packages: &[],
        extra: n_outputs,
        check: check_switch_v1,
    },
    Converter {
        op: "flow.switch",
        versions: (3.0, 3.5),
        module: "flow",
        func: "switch",
        packages: &[],
        extra: n_outputs,
        check: check_switch,
    },
    Converter { op: "data.set", versions: (1.0, 3.5), module: "data", func: "set_", packages: &[], extra: none, check: check_set },
    Converter { op: "data.code", versions: (1.0, 2.0), module: "data", func: "code", packages: &[], extra: none, check: check_code },
    Converter {
        op: "flow.merge",
        versions: (1.0, 1.0),
        module: "flow",
        func: "merge_v1",
        packages: &[],
        extra: none,
        check: check_merge_v1,
    },
    Converter { op: "flow.merge", versions: (2.0, 3.3), module: "flow", func: "merge", packages: &[], extra: none, check: check_merge },
    Converter { op: "flow.loop", versions: (3.0, 3.0), module: "flow", func: "loop", packages: &[], extra: none, check: ok },
    Converter { op: "data.split_out", versions: (1.0, 1.1), module: "data", func: "split_out", packages: &[], extra: none, check: ok },
    Converter { op: "data.aggregate", versions: (1.0, 1.0), module: "transform", func: "aggregate", packages: &[], extra: none, check: ok },
    Converter { op: "data.summarize", versions: (1.0, 1.1), module: "transform", func: "summarize", packages: &[], extra: none, check: ok },
    Converter {
        op: "file.extract",
        versions: (1.0, 1.2),
        module: "files",
        func: "extract_from_file",
        packages: &["openpyxl", "pypdf"],
        extra: none,
        check: check_extract,
    },
    Converter {
        op: "file.convert",
        versions: (1.0, 1.2),
        module: "files",
        func: "convert_to_file",
        packages: &["openpyxl"],
        extra: none,
        check: check_convert,
    },
    Converter {
        op: "data.html",
        versions: (1.0, 1.3),
        module: "html",
        func: "html",
        packages: &["beautifulsoup4", "html5lib"],
        extra: none,
        check: check_html,
    },
    Converter { op: "data.limit", versions: (1.0, 1.0), module: "transform", func: "limit", packages: &[], extra: none, check: ok },
    Converter { op: "data.sort", versions: (1.0, 1.0), module: "transform", func: "sort", packages: &[], extra: none, check: check_sort },
    Converter {
        op: "data.remove_duplicates",
        versions: (1.0, 2.0),
        module: "transform",
        func: "remove_duplicates",
        packages: &[],
        extra: none,
        check: check_remove_duplicates,
    },
    Converter { op: "flow.filter", versions: (2.0, 2.4), module: "flow", func: "filter_", packages: &[], extra: n_outputs, check: ok },
    Converter { op: "flow.wait", versions: (1.0, 1.3), module: "flow", func: "wait", packages: &[], extra: none, check: check_wait },
    Converter {
        op: "flow.respond_to_webhook",
        versions: (1.0, 1.5),
        module: "flow",
        func: "respond_to_webhook",
        packages: &[],
        extra: none,
        check: check_respond,
    },
    Converter { op: "flow.noop", versions: (1.0, 1.0), module: "flow", func: "noop", packages: &[], extra: none, check: ok },
    // ---- AI (generated code calls the provider's API at runtime) ----
    Converter {
        op: "trigger.chat",
        versions: (1.0, 1.5),
        module: "triggers",
        func: "",
        packages: &["fastapi", "uvicorn"],
        extra: none,
        check: check_chat_trigger,
    },
    Converter { op: "ai.agent", versions: (1.6, 3.1), module: "ai", func: "agent", packages: &["httpx"], extra: none, check: check_agent },
    Converter {
        op: "ai.chain_llm",
        versions: (1.3, 1.9),
        module: "ai",
        func: "chain_llm",
        packages: &["httpx"],
        extra: none,
        check: check_chain,
    },
    Converter {
        op: "integration.google_sheets",
        versions: (4.0, 4.7),
        module: "services",
        func: "google_sheets",
        packages: &["httpx"],
        extra: none,
        check: check_sheets,
    },
    Converter {
        op: "integration.google_drive",
        versions: (3.0, 3.0),
        module: "services",
        func: "google_drive",
        packages: &["httpx"],
        extra: none,
        check: check_drive,
    },
    Converter {
        op: "integration.gmail",
        versions: (2.0, 2.2),
        module: "services",
        func: "gmail",
        packages: &["httpx"],
        extra: none,
        check: check_gmail,
    },
    Converter {
        op: "integration.telegram",
        versions: (1.0, 1.2),
        module: "services",
        func: "telegram",
        packages: &["httpx"],
        extra: none,
        check: check_telegram,
    },
    Converter {
        op: "integration.email_send",
        versions: (1.0, 2.1),
        module: "services",
        func: "email_send",
        packages: &[],
        extra: none,
        check: check_email,
    },
    Converter {
        op: "integration.slack",
        versions: (1.0, 2.7),
        module: "services",
        func: "slack",
        packages: &["httpx"],
        extra: none,
        check: check_slack,
    },
    Converter {
        op: "ai.openai",
        versions: (1.0, 2.3),
        module: "ai",
        func: "openai",
        packages: &["httpx"],
        extra: none,
        check: check_openai,
    },
    Converter {
        op: "ai.information_extractor",
        versions: (1.0, 1.2),
        module: "ai",
        func: "information_extractor",
        packages: &["httpx"],
        extra: none,
        check: check_extractor,
    },
    Converter {
        op: "ai.text_classifier",
        versions: (1.0, 1.1),
        module: "ai",
        func: "text_classifier",
        packages: &["httpx"],
        extra: n_outputs,
        check: ok,
    },
    Converter {
        op: "ai.sentiment",
        versions: (1.0, 1.1),
        module: "ai",
        func: "sentiment",
        packages: &["httpx"],
        extra: n_outputs,
        check: ok,
    },
    Converter { op: "ai.model", versions: (1.0, 1.6), module: "ai", func: "", packages: &["httpx"], extra: none, check: check_model },
    Converter { op: "ai.memory.buffer", versions: (1.0, 1.4), module: "ai", func: "", packages: &[], extra: none, check: ok },
    Converter {
        op: "ai.parser.structured",
        versions: (1.0, 1.3),
        module: "ai",
        func: "",
        packages: &[],
        extra: none,
        check: check_structured,
    },
    Converter { op: "ai.parser.item_list", versions: (1.0, 1.0), module: "ai", func: "", packages: &[], extra: none, check: ok },
    Converter { op: "ai.parser.autofixing", versions: (1.0, 1.0), module: "ai", func: "", packages: &[], extra: none, check: ok },
    Converter { op: "ai.tool.calculator", versions: (1.0, 1.0), module: "ai", func: "", packages: &[], extra: none, check: ok },
    Converter { op: "ai.tool.think", versions: (1.0, 1.1), module: "ai", func: "", packages: &[], extra: none, check: ok },
    Converter { op: "ai.tool.wikipedia", versions: (1.0, 1.0), module: "ai", func: "", packages: &["httpx"], extra: none, check: ok },
    Converter {
        op: "flow.stop_and_error",
        versions: (1.0, 1.0),
        module: "flow",
        func: "stop_and_error",
        packages: &[],
        extra: none,
        check: check_stop,
    },
];

/// Find the converter for a node, or explain why there is none.
pub fn lookup(n: &IrNode) -> Result<&'static Converter, String> {
    let candidates: Vec<&Converter> = REGISTRY.iter().filter(|c| c.op == n.op).collect();
    if candidates.is_empty() {
        return Err(format!("no converter for {} ({})", n.source.n8n_type, n.op));
    }
    let v = n.source.type_version;
    let c = candidates
        .into_iter()
        .find(|c| v >= c.versions.0 - 1e-9 && v <= c.versions.1 + 1e-9)
        .ok_or_else(|| format!("{} version {v} is not supported", n.source.n8n_type))?;
    (c.check)(n)?;
    Ok(c)
}

/// Body of `async def run(ctx, inputs)` for a regular (non-trigger) converter.
pub fn run_body(c: &Converter, n: &IrNode) -> Vec<Stmt> {
    let mut args = vec![name("ctx"), name("inputs"), name("PARAMS"), py::num(n.source.type_version)];
    args.extend((c.extra)(n));
    vec![Stmt::Return(Py::Await(Box::new(mcall(c.module, c.func, args))))]
}

/// Python stub for an unsupported node (only generated with `--allow-stubs`).
pub fn stub_body(n: &IrNode, reason: &str) -> Vec<Stmt> {
    vec![Stmt::Raise(py::call(
        name("NotImplementedError"),
        vec![py::s(&format!("n8n node '{}' ({} v{}) was not migrated: {reason}", n.name, n.source.n8n_type, n.source.type_version))],
    ))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_priority_ops_once_per_version_range() {
        for op in [
            "trigger.manual",
            "trigger.webhook",
            "trigger.schedule",
            "http.request",
            "flow.if",
            "flow.switch",
            "data.set",
            "data.code",
            "flow.merge",
            "flow.loop",
            "data.split_out",
            "flow.filter",
            "flow.wait",
            "flow.noop",
            "flow.stop_and_error",
        ] {
            assert!(REGISTRY.iter().any(|c| c.op == op), "{op}");
            assert!(crate::ir::builder::KNOWN_OPS.contains(&op), "{op}");
        }
        for (i, a) in REGISTRY.iter().enumerate() {
            for b in &REGISTRY[i + 1..] {
                assert!(a.op != b.op || a.versions.1 < b.versions.0 || b.versions.1 < a.versions.0, "{} overlaps", a.op);
            }
        }
    }
}

/// What the compiler can convert, per n8n node type: the coverage that `n8n2py coverage`
/// prints and `tools/n8n_sync.py` compares with the latest n8n release.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Coverage {
    pub n8n_type: String,
    pub op: String,
    /// Inclusive typeVersion range with a converter; None = recognised but not converted.
    pub versions: Option<(f64, f64)>,
}

pub fn coverage() -> Vec<Coverage> {
    use crate::frontend::catalog::{AI_CATALOG, AI_PACKAGE, CATALOG};
    use crate::ir::builder::{ai_op_for, op_for};
    let mut out = vec![];
    let all = CATALOG.iter().map(|s| (format!("n8n-nodes-base.{}", s.short_type), op_for(s.short_type), s));
    let ai = AI_CATALOG.iter().map(|s| (format!("{AI_PACKAGE}.{}", s.short_type), ai_op_for(s.short_type), s));
    for (t, op, spec) in all.chain(ai) {
        let Some((_, op)) = op else { continue };
        let convs: Vec<&Converter> = REGISTRY.iter().filter(|c| c.op == op).collect();
        let versions = if convs.is_empty() {
            None
        } else {
            // Converters can be shared by several node types (all chat models): clamp to this type's catalog range.
            let lo = convs.iter().map(|c| c.versions.0).fold(f64::MAX, f64::min).max(spec.min_version);
            let hi = convs.iter().map(|c| c.versions.1).fold(0.0, f64::max).min(spec.max_version);
            (lo <= hi).then_some((lo, hi))
        };
        out.push(Coverage { n8n_type: t, op: op.to_string(), versions });
    }
    out.sort_by(|a, b| a.n8n_type.cmp(&b.n8n_type));
    out
}
