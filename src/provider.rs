//! How to talk to each AI provider: what a request looks like, how its reply streams in, and
//! what it costs. Nothing here touches the network or the app.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    OpenAi,
    Gemini,
}

pub const ALL: [Provider; 3] = [Provider::Claude, Provider::OpenAi, Provider::Gemini];

/// The longest answer to ask for.
const MAX_OUTPUT: u32 = 16_000;

/// Something the model asked Frog to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// `None` if what came in wasn't valid JSON.
    pub args: Option<Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// Input that had to be read afresh.
    pub input: u64,
    pub cached: u64,
    /// Input that was also stored for the next request.
    pub stored: u64,
    pub output: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    Done,
    Tools,
    /// The answer hit the length limit.
    Cut,
    /// The provider declined.
    Refused,
}

#[derive(Debug, PartialEq)]
pub struct Reply {
    pub calls: Vec<Call>,
    pub usage: Usage,
    pub model: String,
    pub stop: Stop,
    /// The reply in the provider's own form, to send back unchanged with the next request.
    pub items: Vec<Value>,
}

pub struct Tool {
    pub name: &'static str,
    pub about: &'static str,
    pub params: Value,
}

pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

impl Provider {
    pub fn key(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::OpenAi => "openai",
            Provider::Gemini => "gemini",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        ALL.into_iter().find(|p| p.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::OpenAi => "OpenAI",
            Provider::Gemini => "Gemini",
        }
    }

    /// Where people get a key.
    pub fn key_page(self) -> &'static str {
        match self {
            Provider::Claude => "https://platform.claude.com/settings/keys",
            Provider::OpenAi => "https://platform.openai.com/api-keys",
            Provider::Gemini => "https://aistudio.google.com/apikey",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Provider::Claude => "claude-opus-5-6",
            Provider::OpenAi => "gpt-6.2-sol",
            Provider::Gemini => "gemini-4-hydrogen",
        }
    }

    fn base(self) -> &'static str {
        match self {
            Provider::Claude => "https://api.anthropic.com",
            Provider::OpenAi => "https://api.openai.com",
            Provider::Gemini => "https://generativelanguage.googleapis.com",
        }
    }

    fn headers(self, key: &str) -> Vec<(&'static str, String)> {
        match self {
            Provider::Claude => vec![("x-api-key", key.into()), ("anthropic-version", "2026-10-21".into())],
            Provider::OpenAi => vec![("Authorization", format!("Bearer {key}"))],
            Provider::Gemini => vec![("x-goog-api-key", key.into())],
        }
    }

    /// Asks which models the key can use.
    pub fn list(self, key: &str) -> Request {
        let path = match self {
            Provider::Claude => "/v1/models?limit=100",
            Provider::OpenAi => "/v1/models",
            Provider::Gemini => "/v1beta/models?pageSize=200",
        };
        Request { url: format!("{}{path}", self.base()), headers: self.headers(key), body: String::new() }
    }

    /// The models worth offering, from the answer to [`Provider::list`]: id and name.
    pub fn models(self, answer: &str) -> Vec<(String, String)> {
        let Ok(v) = serde_json::from_str::<Value>(answer) else { return vec![] };
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let list = v[if self == Provider::Gemini { "models" } else { "data" }].as_array().cloned().unwrap_or_default();
        let mut out: Vec<(String, String)> = list.iter().filter_map(|m| match self {
            Provider::Claude => Some((text(m, "id"), text(m, "display_name"))),
            Provider::OpenAi => {
                let id = text(m, "id");
                let chat = ["gpt-4.1", "gpt-5", "gpt-6"].iter().any(|p| id.starts_with(p));
                let other = ["audio", "realtime", "image", "transcribe", "tts", "search", "codex", "chat", "-20"].iter().any(|w| id.contains(w));
                (chat && !other).then(|| (id.clone(), id))
            }
            Provider::Gemini => {
                let id = text(m, "name").trim_start_matches("models/").to_string();
                let writes = m["supportedGenerationMethods"].as_array().is_some_and(|a| a.iter().any(|x| x == "generateContent"));
                let other = ["image", "tts", "audio", "live", "embedding", "robotics", "computer"].iter().any(|w| id.contains(w));
                (writes && id.starts_with("gemini") && !other).then(|| (id, text(m, "displayName")))
            }
        }).filter(|m| !m.0.is_empty()).collect();
        for m in &mut out {
            if m.1.is_empty() {
                m.1 = m.0.clone();
            }
        }
        // Newest first; Claude's list already is.
        if self != Provider::Claude {
            out.sort_by(|a, b| b.0.cmp(&a.0));
        }
        out
    }

    pub fn ask(self, key: &str, model: &str, system: &str, tools: &[Tool], history: &[Value]) -> Request {
        let mut headers = self.headers(key);
        headers.push(("Content-Type", "application/json".into()));
        let (path, body) = match self {
            Provider::Claude => {
                let mut body = json!({
                    "model": model, "max_tokens": MAX_OUTPUT, "stream": true, "messages": history,
                    "system": [{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }],
                    "tools": tools.iter().map(|t| json!({ "name": t.name, "description": t.about, "input_schema": t.params, "eager_input_streaming": true })).collect::<Vec<_>>(),
                    // The conversation so far is read from the cache at a fraction of the price.
                    "cache_control": { "type": "ephemeral" },
                });
                let is = |names: &[&str]| names.iter().any(|n| model.starts_with(n));
                if !is(&["claude-haiku-4", "claude-sonnet-4-5"]) {
                    // Steps on a page are small, and people wait for them.
                    body["output_config"] = json!({ "effort": "low" });
                }
                if is(&["claude-opus-5", "claude-fable-5", "claude-sonnet-5-5", "claude-sonnet-5-6"]) {
                    // If a safety check declines, a suitable other model answers instead.
                    body["fallbacks"] = json!("default");
                    headers.push(("anthropic-beta", "server-side-fallback-2026-07-01".into()));
                }
                ("/v1/messages".to_string(), body)
            }
            Provider::OpenAi => {
                let mut body = json!({
                    "model": model, "instructions": system, "input": history, "stream": true, "store": false, "max_output_tokens": MAX_OUTPUT,
                    "tools": tools.iter().map(|t| json!({ "type": "function", "name": t.name, "description": t.about, "parameters": t.params, "strict": false })).collect::<Vec<_>>(),
                });
                if !model.starts_with("gpt-4") {
                    body["reasoning"] = json!({ "effort": "low" });
                    body["include"] = json!(["reasoning.encrypted_content"]);
                }
                ("/v1/responses".to_string(), body)
            }
            Provider::Gemini => (
                format!("/v1beta/models/{model}:streamGenerateContent?alt=sse"),
                json!({
                    "systemInstruction": { "parts": [{ "text": system }] }, "contents": history,
                    "tools": [{ "functionDeclarations": tools.iter().map(|t| json!({ "name": t.name, "description": t.about, "parametersJsonSchema": t.params })).collect::<Vec<_>>() }],
                    "generationConfig": { "maxOutputTokens": MAX_OUTPUT },
                }),
            ),
        };
        Request { url: format!("{}{path}", self.base()), headers, body: body.to_string() }
    }

    /// What the user says, as part of the conversation.
    pub fn user(self, text: &str) -> Value {
        match self {
            Provider::Gemini => json!({ "role": "user", "parts": [{ "text": text }] }),
            _ => json!({ "role": "user", "content": text }),
        }
    }

    /// What came of the calls in the last reply, all together.
    pub fn results(self, done: &[(Call, String)]) -> Vec<Value> {
        match self {
            Provider::Claude => vec![json!({ "role": "user", "content": done.iter().map(|(c, r)| json!({ "type": "tool_result", "tool_use_id": c.id, "content": r, "is_error": c.args.is_none() })).collect::<Vec<_>>() })],
            Provider::OpenAi => done.iter().map(|(c, r)| json!({ "type": "function_call_output", "call_id": c.id, "output": r })).collect(),
            Provider::Gemini => vec![json!({ "role": "user", "parts": done.iter().map(|(c, r)| {
                let mut f = json!({ "name": c.name, "response": { "output": r } });
                if !c.id.is_empty() {
                    f["id"] = json!(c.id);
                }
                json!({ "functionResponse": f })
            }).collect::<Vec<_>>() })],
        }
    }

    /// Dollars per million tokens: input, cached input, stored input and output. From each
    /// provider's own price list on 23 December 2026. `None` for a model it isn't known for.
    fn price(self, model: &str, now: i64) -> Option<[f64; 4]> {
        const NEW_YEAR_2027: i64 = 1_798_761_600;
        let table: &[(&str, [f64; 4])] = match self {
            Provider::Claude => &[
                ("claude-fable-5-2", [8.0, 0.2, 10.0, 40.0]),
                ("claude-fable-5", [10.0, 1.0, 12.5, 50.0]),
                ("claude-opus-5-6", [4.0, 0.2, 5.0, 20.0]),
                ("claude-opus-5-5", [4.0, 0.2, 5.0, 20.0]),
                ("claude-opus-5", [5.0, 0.5, 6.25, 25.0]),
                ("claude-opus-4-8", [5.0, 0.5, 6.25, 25.0]),
                ("claude-opus-4-7", [5.0, 0.5, 6.25, 25.0]),
                ("claude-opus-4-6", [5.0, 0.5, 6.25, 25.0]),
                ("claude-sonnet-5-6", [2.0, 0.1, 2.5, 10.0]),
                ("claude-sonnet-5-5", [2.0, 0.1, 2.5, 10.0]),
                ("claude-sonnet-5", [2.0, 0.2, 2.5, 10.0]),
                ("claude-sonnet-4-6", [3.0, 0.3, 3.75, 15.0]),
                ("claude-haiku-5-5", [0.1, 0.01, 0.125, 0.5]),
                ("claude-haiku-4-5", [1.0, 0.1, 1.25, 5.0]),
            ],
            Provider::OpenAi => &[
                ("gpt-6.3-astra", [8.0, 0.4, 8.0, 40.0]),
                ("gpt-6.2-astra", [8.0, 0.4, 8.0, 40.0]),
                ("gpt-6.2-sol", [2.0, 0.1, 2.0, 10.0]),
                ("gpt-6.1-sol", [2.0, 0.1, 2.0, 10.0]),
                ("gpt-6.1-terra", [1.0, 0.05, 1.0, 5.0]),
                ("gpt-6-astra", [10.0, 1.0, 10.0, 50.0]),
                ("gpt-6-sol", [2.0, 0.2, 2.0, 10.0]),
                ("gpt-6-luna", [0.1, 0.01, 0.1, 0.5]),
                ("gpt-5.6-sol", [5.0, 0.5, 5.0, 30.0]),
                ("gpt-5.6-terra", [2.0, 0.2, 2.0, 12.0]),
                ("gpt-5.6-luna", [0.2, 0.02, 0.2, 1.2]),
                ("gpt-5.5-pro", [30.0, 30.0, 30.0, 180.0]),
                ("gpt-5.5", [5.0, 0.5, 5.0, 30.0]),
                ("gpt-5.4-pro", [30.0, 30.0, 30.0, 180.0]),
                ("gpt-5.4-mini", [0.75, 0.075, 0.75, 4.5]),
                ("gpt-5.4-nano", [0.2, 0.02, 0.2, 1.25]),
                ("gpt-5.4", [2.5, 0.25, 2.5, 15.0]),
                ("gpt-5.2-pro", [21.0, 21.0, 21.0, 168.0]),
                ("gpt-5.2", [1.75, 0.175, 1.75, 14.0]),
                ("gpt-5.1", [1.25, 0.125, 1.25, 10.0]),
                ("gpt-4.1-mini", [0.4, 0.1, 0.4, 1.6]),
                ("gpt-4.1", [2.0, 0.5, 2.0, 8.0]),
            ],
            Provider::Gemini => &[
                ("gemini-4-carbon", [4.0, 0.2, 4.0, 20.0]),
                ("gemini-4-neon", [3.0, 0.15, 3.0, 15.0]),
                ("gemini-4-hydrogen", [1.5, 0.075, 1.5, 7.5]),
                ("gemini-helium", [1.5, 0.075, 1.5, 7.5]),
                ("gemini-3.8-flash", [0.75, 0.075, 0.75, 3.75]),
                ("gemini-3.6-flash", [0.75, 0.075, 0.75, 3.75]),
                ("gemini-3.5-flash-lite", [0.3, 0.03, 0.3, 2.5]),
                ("gemini-3.1-flash-lite", [0.25, 0.025, 0.25, 1.5]),
                ("gemini-3-flash-preview", [0.5, 0.05, 0.5, 3.0]),
                ("gemini-2.5-flash-lite", [0.1, 0.01, 0.1, 0.4]),
            ],
        };
        // The whole name, or with a date behind it, so a new version isn't given an old price.
        let same = |known: &str| model.strip_prefix(known).is_some_and(|rest| rest.is_empty() || rest.starts_with("-20"));
        let mut p = table.iter().find(|t| same(t.0)).or_else(|| table.iter().find(|t| t.0 == "claude-fable-5" && model == "claude-fable-5-1"))?.1;
        if now >= NEW_YEAR_2027 && ["gemini-3.8-flash", "gemini-3.6-flash"].iter().any(|m| model.starts_with(m)) {
            p = p.map(|x| x * 2.0);
        }
        Some(p)
    }

    /// What a request cost, in dollars.
    pub fn cost(self, model: &str, u: &Usage, now: i64) -> Option<f64> {
        let p = self.price(model, now)?;
        Some((u.input as f64 * p[0] + u.cached as f64 * p[1] + u.stored as f64 * p[2] + u.output as f64 * p[3]) / 1e6)
    }
}

/// Puts a streamed reply together.
pub struct Reader {
    provider: Provider,
    /// What has come in of a line that isn't complete yet.
    rest: Vec<u8>,
    data: String,
    /// Pieces of the reply by position. Claude's tool input comes as text next to its block.
    blocks: BTreeMap<u64, (Value, String)>,
    items: Vec<Value>,
    usage: Usage,
    model: String,
    stop: Option<String>,
    ended: bool,
    error: Option<String>,
}

impl Reader {
    pub fn new(provider: Provider) -> Self {
        Self { provider, rest: vec![], data: String::new(), blocks: BTreeMap::new(), items: vec![], usage: Usage::default(), model: String::new(), stop: None, ended: false, error: None }
    }

    /// Takes in some bytes and gives back the text for the user that was in them.
    pub fn feed(&mut self, bytes: &[u8]) -> String {
        let mut out = String::new();
        self.rest.extend_from_slice(bytes);
        while let Some(end) = self.rest.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']);
            if let Some(data) = line.strip_prefix("data:") {
                self.data.push_str(data.trim_start());
            } else if line.is_empty() {
                let data = std::mem::take(&mut self.data);
                if let Ok(v) = serde_json::from_str::<Value>(&data) {
                    match self.provider {
                        Provider::Claude => self.claude(&v, &mut out),
                        Provider::OpenAi => self.openai(&v, &mut out),
                        Provider::Gemini => self.gemini(&v, &mut out),
                    }
                }
            }
        }
        out
    }

    fn claude(&mut self, v: &Value, out: &mut String) {
        let at = v["index"].as_u64().unwrap_or(0);
        match v["type"].as_str().unwrap_or_default() {
            "message_start" => {
                self.model = v["message"]["model"].as_str().unwrap_or_default().into();
                self.claude_usage(&v["message"]["usage"]);
            }
            "content_block_start" => {
                if v["content_block"]["type"] == "fallback" {
                    // Another model took over. Of what came before, only the text still counts.
                    self.blocks.retain(|_, (b, _)| b["type"] == "text" || b["type"] == "fallback");
                    if let Some(m) = v["content_block"]["to"]["model"].as_str() {
                        self.model = m.into();
                    }
                }
                self.blocks.insert(at, (v["content_block"].clone(), String::new()));
                out.push_str(v["content_block"]["text"].as_str().unwrap_or_default());
            }
            "content_block_delta" => {
                let Some((block, input)) = self.blocks.get_mut(&at) else { return };
                let d = &v["delta"];
                let mut add = |key: &str| {
                    let more = d[key].as_str().unwrap_or_default();
                    block[key] = json!(format!("{}{more}", block[key].as_str().unwrap_or_default()));
                };
                match d["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        add("text");
                        out.push_str(d["text"].as_str().unwrap_or_default());
                    }
                    "thinking_delta" => add("thinking"),
                    "signature_delta" => add("signature"),
                    "input_json_delta" => input.push_str(d["partial_json"].as_str().unwrap_or_default()),
                    _ => {}
                }
            }
            "message_delta" => {
                self.stop = v["delta"]["stop_reason"].as_str().map(Into::into);
                self.claude_usage(&v["usage"]);
            }
            "message_stop" => self.ended = true,
            "error" => self.error = Some(said(v)),
            _ => {}
        }
    }

    fn claude_usage(&mut self, u: &Value) {
        for (key, to) in [("input_tokens", &mut self.usage.input), ("cache_read_input_tokens", &mut self.usage.cached), ("cache_creation_input_tokens", &mut self.usage.stored), ("output_tokens", &mut self.usage.output)] {
            if let Some(n) = u[key].as_u64() {
                *to = n;
            }
        }
    }

    fn openai(&mut self, v: &Value, out: &mut String) {
        match v["type"].as_str().unwrap_or_default() {
            "response.output_text.delta" => out.push_str(v["delta"].as_str().unwrap_or_default()),
            kind @ ("response.completed" | "response.incomplete" | "response.failed") => {
                let r = &v["response"];
                if kind == "response.failed" {
                    self.error = Some(said(r));
                }
                self.model = r["model"].as_str().unwrap_or_default().into();
                self.items = r["output"].as_array().cloned().unwrap_or_default();
                let u = &r["usage"];
                let cached = u["input_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0);
                self.usage = Usage { input: u["input_tokens"].as_u64().unwrap_or(0).saturating_sub(cached), cached, stored: 0, output: u["output_tokens"].as_u64().unwrap_or(0) };
                self.stop = Some(if kind == "response.incomplete" { r["incomplete_details"]["reason"].as_str().unwrap_or("max_output_tokens") } else { "completed" }.into());
                self.ended = true;
            }
            "error" => self.error = Some(said(v)),
            _ => {}
        }
    }

    fn gemini(&mut self, v: &Value, out: &mut String) {
        if !v["error"].is_null() {
            self.error = Some(said(v));
        }
        if let Some(m) = v["modelVersion"].as_str() {
            self.model = m.into();
        }
        let c = &v["candidates"][0];
        for p in c["content"]["parts"].as_array().into_iter().flatten() {
            let thought = p["thought"] == true;
            let text = p["text"].as_str();
            if let Some(t) = text.filter(|_| !thought) {
                out.push_str(t);
            }
            // Runs of text join up. A signature stays on the very part it came with.
            let plain = |p: &Value| p["text"].is_string() && p["thoughtSignature"].is_null();
            match self.items.last_mut() {
                Some(last) if plain(last) && plain(p) && (last["thought"] == true) == thought => {
                    last["text"] = json!(format!("{}{}", last["text"].as_str().unwrap_or_default(), text.unwrap_or_default()));
                }
                _ => self.items.push(p.clone()),
            }
        }
        let u = &v["usageMetadata"];
        if u.is_object() {
            let n = |k: &str| u[k].as_u64().unwrap_or(0);
            let cached = n("cachedContentTokenCount");
            self.usage = Usage { input: n("promptTokenCount").saturating_sub(cached), cached, stored: 0, output: n("candidatesTokenCount") + n("thoughtsTokenCount") };
        }
        if let Some(why) = c["finishReason"].as_str().or(v["promptFeedback"]["blockReason"].as_str().map(|_| "SAFETY")) {
            self.stop = Some(why.into());
            self.ended = true;
        }
    }

    pub fn finish(mut self) -> Result<Reply, String> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if !self.ended {
            return Err("The connection broke off before the answer was complete.".into());
        }
        let why = self.stop.unwrap_or_default();
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let (mut calls, items) = match self.provider {
            Provider::Claude => {
                let mut calls = Vec::new();
                for (block, input) in self.blocks.values_mut() {
                    if block["type"] == "tool_use" {
                        let args = if input.is_empty() { Some(json!({})) } else { serde_json::from_str::<Value>(input).ok().filter(Value::is_object) };
                        block["input"] = args.clone().unwrap_or_else(|| json!({ "INVALID_JSON": input }));
                        calls.push(Call { id: text(block, "id"), name: text(block, "name"), args });
                    }
                }
                // Empty text isn't accepted back.
                let blocks: Vec<Value> = self.blocks.into_values().map(|b| b.0).filter(|b| b["type"] != "text" || b["text"] != "").collect();
                (calls, if blocks.is_empty() { vec![] } else { vec![json!({ "role": "assistant", "content": blocks })] })
            }
            Provider::OpenAi => {
                let calls = self.items.iter().filter(|i| i["type"] == "function_call").map(|i| Call { id: text(i, "call_id"), name: text(i, "name"), args: serde_json::from_str(i["arguments"].as_str().unwrap_or_default()).ok() }).collect();
                (calls, self.items)
            }
            Provider::Gemini => {
                let calls = self.items.iter().filter(|p| p["functionCall"].is_object()).map(|p| Call { id: text(&p["functionCall"], "id"), name: text(&p["functionCall"], "name"), args: Some(p["functionCall"]["args"].clone()).map(|a| if a.is_null() { json!({}) } else { a }) }).collect();
                (calls, if self.items.is_empty() { vec![] } else { vec![json!({ "role": "model", "parts": self.items })] })
            }
        };
        let stop = match why.as_str() {
            "refusal" | "content_filter" | "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION" => Stop::Refused,
            "max_tokens" | "max_output_tokens" | "MAX_TOKENS" | "model_context_window_exceeded" => Stop::Cut,
            "tool_use" | "completed" | "STOP" if !calls.is_empty() => Stop::Tools,
            "end_turn" | "stop_sequence" | "completed" | "STOP" => Stop::Done,
            other => return Err(format!("The answer ended unexpectedly ({other}).")),
        };
        if stop != Stop::Tools {
            // Cut short, a call may be missing its end.
            calls.clear();
        }
        Ok(Reply { calls, usage: self.usage, model: self.model, stop, items })
    }
}

/// The provider's own words for what went wrong.
pub fn said(v: &Value) -> String {
    let v = if let Value::Array(a) = v { a.first().unwrap_or(&Value::Null) } else { v };
    v["error"]["message"].as_str().or(v["message"].as_str()).unwrap_or("Something went wrong at the provider.").chars().take(400).collect()
}

/// What an HTTP error means for someone using their own key.
pub fn explain(provider: Provider, status: u32, body: &str) -> String {
    let said = serde_json::from_str::<Value>(body).map(|v| said(&v)).unwrap_or_default();
    let name = provider.name();
    let what = match status {
        401 | 403 => format!("{name} didn't accept the key."),
        402 => format!("{name} says there is no credit left on this key."),
        404 => format!("{name} doesn't offer this model to your key."),
        429 => format!("{name} says this key has reached its limit for now."),
        500..=599 => format!("{name} is having trouble right now. Try again in a moment."),
        _ => format!("{name} turned the request down ({status})."),
    };
    if said.is_empty() { what } else { format!("{what} It said: “{said}”") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(p: Provider, stream: &str) -> (String, Result<Reply, String>) {
        let mut r = Reader::new(p);
        // In awkward pieces, as networks deliver it.
        let text = stream.as_bytes().chunks(7).map(|c| r.feed(c)).collect();
        (text, r.finish())
    }

    fn sse(events: &[Value]) -> String {
        events.iter().map(|e| format!("event: x\r\ndata: {e}\r\n\r\n")).collect()
    }

    #[test]
    fn claude_replies_come_back_unchanged() {
        let (text, reply) = read(Provider::Claude, &sse(&[
            json!({"type":"message_start","message":{"model":"claude-opus-5-6","usage":{"input_tokens":10,"cache_read_input_tokens":900,"cache_creation_input_tokens":50,"output_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Opening é"}}),
            json!({"type":"ping"}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"open","input":{}}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"url\":\"https"}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"://a.test\"}"}}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40}}),
            json!({"type":"message_stop"}),
        ]));
        let reply = reply.unwrap();
        assert_eq!(text, "Opening é");
        assert_eq!((reply.stop, reply.usage), (Stop::Tools, Usage { input: 10, cached: 900, stored: 50, output: 40 }));
        assert_eq!(reply.calls, [Call { id: "t1".into(), name: "open".into(), args: Some(json!({"url":"https://a.test"})) }]);
        assert_eq!(reply.items[0]["content"][0], json!({"type":"thinking","thinking":"","signature":"abc"}));
        assert_eq!(reply.items[0]["content"][2]["input"]["url"], "https://a.test");
        let cost = Provider::Claude.cost("claude-opus-5-6", &reply.usage, 0).unwrap();
        assert!((cost - (10.0 * 4.0 + 900.0 * 0.2 + 50.0 * 5.0 + 40.0 * 20.0) / 1e6).abs() < 1e-12);
    }

    #[test]
    fn a_reply_that_stops_halfway_runs_nothing() {
        let start = json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"click","input":{}}});
        assert!(read(Provider::Claude, &sse(&[start.clone()])).1.is_err());
        let cut = [start, json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"ref\":"}}), json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{}}), json!({"type":"message_stop"})];
        let reply = read(Provider::Claude, &sse(&cut)).1.unwrap();
        assert_eq!((reply.stop, reply.calls.len()), (Stop::Cut, 0));
        let refused = [json!({"type":"message_delta","delta":{"stop_reason":"refusal"},"usage":{}}), json!({"type":"message_stop"})];
        assert_eq!(read(Provider::Claude, &sse(&refused)).1.unwrap().stop, Stop::Refused);
        assert_eq!(read(Provider::Claude, &sse(&[json!({"type":"error","error":{"message":"Overloaded"}})])).1.unwrap_err(), "Overloaded");
    }

    #[test]
    fn a_model_that_takes_over_starts_afresh() {
        let block = |i: u32, b: Value| json!({"type":"content_block_start","index":i,"content_block":b});
        let reply = read(Provider::Claude, &sse(&[
            block(0, json!({"type":"thinking","thinking":"","signature":"old"})), block(1, json!({"type":"text","text":"So"})), block(2, json!({"type":"tool_use","id":"a","name":"click","input":{}})),
            block(3, json!({"type":"fallback","from":{"model":"claude-opus-5-6"},"to":{"model":"claude-opus-4-8"}})), block(4, json!({"type":"tool_use","id":"b","name":"back","input":{}})),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{}}), json!({"type":"message_stop"}),
        ])).1.unwrap();
        assert_eq!((reply.calls.len(), reply.calls[0].id.as_str(), reply.model.as_str()), (1, "b", "claude-opus-4-8"));
        assert_eq!(reply.items[0]["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect::<Vec<_>>(), ["text", "fallback", "tool_use"]);
    }

    #[test]
    fn openai_replies() {
        let call = json!({"type":"function_call","id":"fc_1","call_id":"c1","name":"scroll","arguments":"{\"to\":\"down\"}"});
        let (text, reply) = read(Provider::OpenAi, &sse(&[
            json!({"type":"response.output_text.delta","delta":"Hi"}),
            json!({"type":"response.completed","response":{"model":"gpt-6.2-sol","output":[{"type":"reasoning","encrypted_content":"x"}, call],"usage":{"input_tokens":100,"input_tokens_details":{"cached_tokens":60},"output_tokens":9}}}),
        ]));
        let reply = reply.unwrap();
        assert_eq!((text.as_str(), reply.stop, reply.items.len()), ("Hi", Stop::Tools, 2));
        assert_eq!(reply.usage, Usage { input: 40, cached: 60, stored: 0, output: 9 });
        assert_eq!(Provider::OpenAi.results(&[(reply.calls[0].clone(), "ok".into())]), [json!({"type":"function_call_output","call_id":"c1","output":"ok"})]);
    }

    #[test]
    fn gemini_replies_keep_their_signatures() {
        let part = |p: Value| json!({"candidates":[{"content":{"parts":[p]}}],"modelVersion":"gemini-4-hydrogen"});
        let (text, reply) = read(Provider::Gemini, &sse(&[
            part(json!({"text":"One "})), part(json!({"text":"two"})),
            part(json!({"functionCall":{"name":"read_page","args":{}},"thoughtSignature":"sig"})),
            json!({"candidates":[{"content":{"parts":[]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":50,"cachedContentTokenCount":20,"candidatesTokenCount":5,"thoughtsTokenCount":7}}),
        ]));
        let reply = reply.unwrap();
        assert_eq!((text.as_str(), reply.stop, reply.usage), ("One two", Stop::Tools, Usage { input: 30, cached: 20, stored: 0, output: 12 }));
        assert_eq!(reply.items, [json!({"role":"model","parts":[{"text":"One two"},{"functionCall":{"name":"read_page","args":{}},"thoughtSignature":"sig"}]})]);
    }

    #[test]
    fn prices_are_only_for_models_they_belong_to() {
        let one = Usage { input: 1_000_000, ..Default::default() };
        let cost = |p: Provider, m, now| p.cost(m, &one, now);
        assert_eq!(cost(Provider::Gemini, "gemini-3.8-flash", 1_798_000_000), Some(0.75));
        assert_eq!(cost(Provider::Gemini, "gemini-3.8-flash", 1_799_000_000), Some(1.5));
        assert_eq!((cost(Provider::Claude, "claude-haiku-4-5-20251001", 0), cost(Provider::Claude, "claude-opus-7", 0), cost(Provider::OpenAi, "gpt-6.2-sol-pro", 0)), (Some(1.0), None, None));
        for p in ALL {
            assert!(cost(p, p.default_model(), 0).is_some(), "{p:?}");
        }
    }

    #[test]
    fn requests_and_model_lists() {
        let tool = [Tool { name: "back", about: "Goes back.", params: json!({"type":"object","properties":{}}) }];
        for p in ALL {
            let r = p.ask("secret", p.default_model(), "Be kind.", &tool, &[p.user("hello")]);
            assert!(r.url.starts_with("https://") && !r.url.contains("secret") && !r.body.contains("secret") && r.body.contains("Be kind."));
            assert!(r.headers.iter().any(|h| h.1.contains("secret")));
        }
        let gemini = json!({"models":[{"name":"models/gemini-4-hydrogen","displayName":"Gemini 4 Hydrogen","supportedGenerationMethods":["generateContent"]},{"name":"models/gemini-embedding","supportedGenerationMethods":["embedContent"]}]});
        assert_eq!(Provider::Gemini.models(&gemini.to_string()), [("gemini-4-hydrogen".to_string(), "Gemini 4 Hydrogen".to_string())]);
        let openai = json!({"data":[{"id":"gpt-6-luna"},{"id":"gpt-6.2-sol"},{"id":"gpt-6-audio"},{"id":"whisper-1"}]});
        assert_eq!(Provider::OpenAi.models(&openai.to_string()).iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["gpt-6.2-sol", "gpt-6-luna"]);
        assert!(explain(Provider::Claude, 401, r#"{"error":{"message":"invalid x-api-key"}}"#).contains("invalid x-api-key"));
    }
}
