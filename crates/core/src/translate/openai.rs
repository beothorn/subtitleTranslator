//! OpenAI-backed translator implementation.
//! It uses JSON mode for subtitle translation. The model defaults to the cheap
//! GPT-5 nano and can be changed with the `OPENAI_MODEL` environment variable.

use super::{IndexedLine, Translator};
use anyhow::{anyhow, Result};
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tracing::{debug, info, trace};

/// Default human-readable language name used in prompts.
const DEFAULT_LANGUAGE: &str = "Brazilian Portuguese";

/// Default model: the cheapest one, which is good enough for translations.
const DEFAULT_MODEL: &str = "gpt-5-nano";

/// Return the value only when it has some non-blank content.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// Replace the `$LANGUAGE` token in the provided template with `language`.
fn with_language(template: &str, language: &str) -> String {
    // Here we swap the language placeholder so prompts can be edited independently from code.
    template.replace("$LANGUAGE", language)
}

/// Translator that delegates to the OpenAI chat completion API.
pub struct OpenAiTranslator {
    client: Client,
    api_key: String,
    base_url: String,
    model: String,
}

impl OpenAiTranslator {
    /// Create a new translator.
    /// The API key is `api_key` or, when `None`, the `OPENAI_API_KEY` variable.
    /// The model is `model` or, when `None`, the `OPENAI_MODEL` variable, and
    /// finally `DEFAULT_MODEL`. Empty values count as unset, so CLI arguments
    /// always win over the environment.
    pub fn new(api_key: Option<String>, model: Option<String>) -> Result<Self> {
        trace!("OpenAiTranslator::new");
        let key = non_empty(api_key)
            .or_else(|| non_empty(std::env::var("OPENAI_API_KEY").ok()))
            .ok_or_else(|| anyhow!("missing API key: use --api-key or OPENAI_API_KEY"))?;
        let base = std::env::var("OPENAI_BASE_URL")
            .unwrap_or_else(|_| "https://api.openai.com".to_string());
        let timeout = std::env::var("OPENAI_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(180);
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(timeout))
            .build()?;
        let model = non_empty(model)
            .or_else(|| non_empty(std::env::var("OPENAI_MODEL").ok()))
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());
        debug!("using base_url={base} model={model}");
        Ok(Self {
            client,
            api_key: key,
            base_url: base,
            model,
        })
    }

    /// Send a JSON body to the chat completions endpoint and return the JSON response.
    fn post_chat(&self, body: Value) -> Result<Value> {
        trace!("post_chat");
        debug!(request = %body);
        let url = format!("{}/v1/chat/completions", self.base_url);
        loop {
            info!("sending request to OpenAI");
            let start = Instant::now();
            let resp = self
                .client
                .post(&url)
                .bearer_auth(&self.api_key)
                .json(&body)
                .send();
            let resp = match resp {
                Ok(r) => r,
                Err(err) => {
                    if err.is_timeout() {
                        info!(
                            "openai request timed out after {} ms, retrying",
                            start.elapsed().as_millis()
                        );
                        debug!(?err);
                        continue;
                    }
                    info!(
                        "openai request failed after {} ms",
                        start.elapsed().as_millis()
                    );
                    debug!(?err);
                    return Err(err.into());
                }
            };
            let status = resp.status();
            let text = resp.text()?;
            info!(
                "openai responded in {} ms with status {}",
                start.elapsed().as_millis(),
                status
            );
            debug!(response = %text);
            if !status.is_success() {
                return Err(anyhow!("openai error: {status} {text}"));
            }
            return Ok(serde_json::from_str(&text)?);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::MockServer;
    use serde_json::json;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Verify that we can translate a batch using a mocked OpenAI server.
    #[test]
    fn translates_with_mock_server() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("OPENAI_API_KEY", "test");
        let server = MockServer::start();
        std::env::set_var("OPENAI_BASE_URL", server.base_url());
        let _m = server.mock(|when, then| {
            when.method(httpmock::Method::POST)
                .path("/v1/chat/completions");
            let content = serde_json::to_string(&json!({
                "translatedLines": [{"index": "1", "translation": "ola"}]
            }))
            .unwrap();
            then.status(200).json_body(json!({
                "choices": [{
                    "message": {"content": content}
                }]
            }));
        });
        let tr = OpenAiTranslator::new(None, None).unwrap();
        let out = tr
            .translate_batch(
                "sum",
                &[],
                &[IndexedLine {
                    index: 1,
                    text: "hi".into(),
                }],
                "pt-BR",
            )
            .unwrap();
        assert_eq!(
            out,
            vec![IndexedLine {
                index: 1,
                text: "ola".to_string()
            }]
        );
    }

    /// Verify the glossary prompt mentions Brazilian Portuguese.
    #[test]
    fn glossary_mentions_language() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("OPENAI_API_KEY", "test");
        let server = MockServer::start();
        std::env::set_var("OPENAI_BASE_URL", server.base_url());
        let m = server.mock(|when, then| {
            when.method(httpmock::Method::POST)
                .path("/v1/chat/completions")
                .body_contains("Brazilian Portuguese");
            then.status(200).json_body(json!({
                "choices": [{
                    "message": {"content": "sum"}
                }]
            }));
        });
        let tr = OpenAiTranslator::new(None, None).unwrap();
        let out = tr.build_glossary(&["hi".to_string()]).unwrap();
        assert_eq!(out, "sum");
        m.assert();
    }

    /// Without `OPENAI_MODEL` the cheap default model is sent; with it set,
    /// the requested model is sent instead; an empty value falls back to default.
    #[test]
    fn model_is_configurable_with_cheap_default() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("OPENAI_API_KEY", "test");
        std::env::remove_var("OPENAI_MODEL");
        assert_eq!(
            OpenAiTranslator::new(None, None).unwrap().model,
            "gpt-5-nano"
        );
        std::env::set_var("OPENAI_MODEL", "luna");
        assert_eq!(OpenAiTranslator::new(None, None).unwrap().model, "luna");
        std::env::set_var("OPENAI_MODEL", "  ");
        assert_eq!(
            OpenAiTranslator::new(None, None).unwrap().model,
            "gpt-5-nano"
        );
        std::env::remove_var("OPENAI_MODEL");
    }

    /// Explicit arguments (the CLI flags) must win over the environment, and
    /// a missing key everywhere must be a clear error instead of a panic.
    #[test]
    fn arguments_override_environment_and_key_is_required() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("OPENAI_API_KEY", "env-key");
        std::env::set_var("OPENAI_MODEL", "env-model");
        let tr = OpenAiTranslator::new(Some("arg-key".into()), Some("arg-model".into())).unwrap();
        assert_eq!(
            (tr.api_key.as_str(), tr.model.as_str()),
            ("arg-key", "arg-model")
        );
        std::env::remove_var("OPENAI_API_KEY");
        std::env::remove_var("OPENAI_MODEL");
        assert!(OpenAiTranslator::new(None, None).is_err());
        assert!(OpenAiTranslator::new(Some(" ".into()), None).is_err());
    }

    /// The configured model must actually appear in the request body.
    #[test]
    fn configured_model_is_sent_in_request() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("OPENAI_API_KEY", "test");
        std::env::set_var("OPENAI_MODEL", "luna");
        let server = MockServer::start();
        std::env::set_var("OPENAI_BASE_URL", server.base_url());
        let m = server.mock(|when, then| {
            when.method(httpmock::Method::POST)
                .path("/v1/chat/completions")
                .body_contains("\"model\":\"luna\"");
            then.status(200).json_body(json!({
                "choices": [{"message": {"content": "sum"}}]
            }));
        });
        let tr = OpenAiTranslator::new(None, None).unwrap();
        tr.build_glossary(&["hi".to_string()]).unwrap();
        m.assert();
        std::env::remove_var("OPENAI_MODEL");
    }

    /// Ensure we retry when the first request times out.
    #[test]
    fn retries_on_timeout() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("OPENAI_API_KEY", "test");
        std::env::set_var("OPENAI_TIMEOUT_SECS", "1");
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let mut buf = [0; 1024];
                let _ = stream.read(&mut buf);
                if i == 0 {
                    thread::sleep(std::time::Duration::from_millis(1500));
                } else {
                    let content = serde_json::to_string(&json!({
                        "translatedLines": [{"index": "1", "translation": "ola"}]
                    }))
                    .unwrap();
                    let body = serde_json::to_string(&json!({
                        "choices": [{"message": {"content": content}}]
                    }))
                    .unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });
        std::env::set_var("OPENAI_BASE_URL", format!("http://{}", addr));
        let tr = OpenAiTranslator::new(None, None).unwrap();
        let out = tr
            .translate_batch(
                "sum",
                &[],
                &[IndexedLine {
                    index: 1,
                    text: "hi".into(),
                }],
                "pt-BR",
            )
            .unwrap();
        assert_eq!(
            out,
            vec![IndexedLine {
                index: 1,
                text: "ola".to_string()
            }]
        );
        std::env::remove_var("OPENAI_TIMEOUT_SECS");
    }
}

impl Translator for OpenAiTranslator {
    /// Translate a batch of subtitle lines, using summary and previous context.
    fn translate_batch(
        &self,
        summary: &str,
        prev: &[String],
        lines: &[IndexedLine],
        target_locale: &str,
    ) -> Result<Vec<IndexedLine>> {
        trace!("translate_batch lines={} prev={}", lines.len(), prev.len());
        let prev_text = prev.join("\n");
        let curr_json = json!({
            "translatedLines": lines
                .iter()
                .map(|l| json!({
                    "index": l.index.to_string(),
                    "translation": l.text.clone(),
                }))
                .collect::<Vec<_>>()
        });
        let curr_text = serde_json::to_string_pretty(&curr_json)?;
        let example_in = r#"{
  "translatedLines" :[
    {
      "index": "1",
      "translation": "<i>- Previously on</i> \n<i>\"President Alien\"...</i>"
    },{
      "index": "2",
      "translation": "<i>- There is a deadly blob</i>\n<i>running around.</i>"
    },{
      "index": "3",
      "translation": "- I called in\nAgent Baxter Boy"
    }]
}"#;
        let example_out = r#"{
  "translatedLines" :[
    {
      "index": "1",
      "translation": "<i>-Anteriormente em</i> \n<i>\"Presidente Alien\"...</i>"
    },{
      "index": "2",
      "translation": "<i>- Tem um blob assassino</i>\n<i>à solta.</i>"
    },{
      "index": "3",
      "translation": "- Eu chamei o \nAgente Baxter Boy"
    }]
}"#;
        let system_prompt = with_language(
            include_str!("prompts/translate_system.prompt"),
            DEFAULT_LANGUAGE,
        );
        let user_prompt = include_str!("prompts/translate_user.prompt")
            .replace("$SUMMARY", summary)
            .replace("$PREVIOUS_LINES", &prev_text)
            .replace("$TARGET_LOCALE", target_locale)
            .replace("$EXAMPLE_IN", example_in)
            .replace("$EXAMPLE_OUT", example_out)
            .replace("$LINES", &curr_text);
        let messages = vec![
            json!({ "role": "system", "content": system_prompt }),
            json!({ "role": "user", "content": user_prompt }),
        ];
        let body = json!({
            "model": self.model,
            "response_format": {"type": "json_object"},
            "messages": messages,
        });
        let value = self.post_chat(body)?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing content"))?;
        let data: Value = serde_json::from_str(content)?;
        let arr = data["translatedLines"]
            .as_array()
            .ok_or_else(|| anyhow!("no translatedLines"))?;
        Ok(arr
            .iter()
            .filter_map(|v| {
                let idx = v["index"].as_str()?.parse().ok()?;
                let text = v["translation"].as_str()?.to_string();
                Some(IndexedLine { index: idx, text })
            })
            .collect())
    }
    /// Ask OpenAI for a summary and glossary based on sample lines.
    fn build_glossary(&self, sample: &[String]) -> Result<String> {
        trace!("build_glossary sample_lines={}", sample.len());
        let text = sample.join("\n");
        let system_prompt = with_language(
            include_str!("prompts/glossary_system.prompt"),
            DEFAULT_LANGUAGE,
        );
        let messages = vec![
            json!({ "role": "system", "content": system_prompt }),
            json!({ "role": "user", "content": text }),
        ];
        let body = json!({
            "model": self.model,
            "messages": messages,
        });
        let value = self.post_chat(body)?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing content"))?;
        Ok(content.to_string())
    }
}
