//! Offline translator implementation.
//! It sends lines to a LibreTranslate-compatible HTTP server (the Docker image
//! runs one locally), so no API key or internet access is needed. This backend
//! translates line by line: it ignores the glossary and the previous lines.

use super::{IndexedLine, Translator};
use anyhow::{anyhow, Context, Result};
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::time::Duration;
use tracing::{debug, trace};

/// Where the offline translation server listens when nothing else is set.
const DEFAULT_URL: &str = "http://127.0.0.1:5000";

/// The offline engines the server can run, from the lightest to the heaviest
/// in quality terms: Argos (default), the two Opus-MT sizes and a tiny LLM.
pub const ENGINES: [&str; 4] = ["argos", "opus-small", "opus-big", "llm"];

/// Engine used when none is chosen.
pub const DEFAULT_ENGINE: &str = "argos";

/// Translator that delegates to a LibreTranslate-compatible server.
pub struct LocalTranslator {
    client: Client,
    url: String,
    engine: String,
}

/// One subtitle text split into the pieces that are sent to the server,
/// plus what we need to put it back together afterwards.
#[derive(Debug, PartialEq)]
struct Prepared {
    segments: Vec<String>,
    /// True when each segment is a speaker line ("- Hi" / "- Hello").
    dialogue: bool,
    /// True when the whole text was wrapped in `<i>...</i>`.
    italic: bool,
}

impl LocalTranslator {
    /// Create a translator. The server URL is `url`, else `OFFLINE_URL`, else
    /// `DEFAULT_URL`. `engine` is one of `ENGINES` (default `DEFAULT_ENGINE`);
    /// an unknown name is an error so a typo is not silently ignored.
    pub fn new(url: Option<String>, engine: Option<String>) -> Result<Self> {
        trace!("LocalTranslator::new");
        let engine = engine
            .filter(|e| !e.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ENGINE.to_string());
        if !ENGINES.contains(&engine.as_str()) {
            return Err(anyhow!(
                "unknown offline engine '{engine}', use one of {ENGINES:?}"
            ));
        }
        let url = url
            .filter(|u| !u.trim().is_empty())
            .or_else(|| std::env::var("OFFLINE_URL").ok())
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_URL.to_string());
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(600))
            .build()?;
        debug!("using offline server {url} engine {engine}");
        Ok(Self {
            client,
            url,
            engine,
        })
    }

    /// Send `texts` in one request and return the translations in the same order.
    /// It fails if the server answers a different number of items, because
    /// then we could not tell which translation belongs to which line.
    fn translate_texts(&self, texts: &[String], target: &str) -> Result<Vec<String>> {
        trace!("translate_texts count={}", texts.len());
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({
            "q": texts, "source": "en", "target": target,
            "format": "text", "engine": self.engine,
        });
        let url = format!("{}/translate", self.url.trim_end_matches('/'));
        let resp = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .with_context(|| format!("offline translation server not reachable at {url}"))?;
        let status = resp.status();
        let value: Value = resp
            .json()
            .with_context(|| format!("bad reply ({status})"))?;
        if !status.is_success() {
            return Err(anyhow!("offline server returned {status}: {value}"));
        }
        let out: Vec<String> = value["translatedText"]
            .as_array()
            .ok_or_else(|| anyhow!("offline server reply has no translatedText"))?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if out.len() != texts.len() {
            return Err(anyhow!("sent {} texts, got {}", texts.len(), out.len()));
        }
        Ok(out)
    }
}

/// Turn the locale used by the app ("pt-BR") into the language code the
/// offline server expects. Argos calls Brazilian Portuguese "pb" (its plain
/// "pt" is European Portuguese), so that one is special-cased.
fn server_language(target_locale: &str) -> &str {
    trace!("server_language target_locale={target_locale}");
    if target_locale.eq_ignore_ascii_case("pt-BR") {
        return "pb";
    }
    target_locale.split('-').next().unwrap_or(target_locale)
}

/// Split a subtitle text into what we send to the server.
/// The way this works: speaker lines ("- a" / "- b") are translated one by one
/// and keep their line breaks; any other multi-line text is joined with spaces
/// because a sentence is often broken in two lines and translating the halves
/// separately gives bad results. A wrapping `<i>` tag is removed here and
/// restored in `rebuild`, since translators tend to mangle tags.
fn prepare(text: &str) -> Prepared {
    trace!("prepare text_len={}", text.len());
    let trimmed = text.trim();
    let italic = trimmed.starts_with("<i>") && trimmed.ends_with("</i>") && trimmed.len() >= 7;
    let inner = if italic {
        &trimmed[3..trimmed.len() - 4]
    } else {
        trimmed
    };
    let lines: Vec<&str> = inner
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let dialogue = lines.len() > 1 && lines.iter().all(|l| l.starts_with('-'));
    let segments = if dialogue {
        lines
            .iter()
            .map(|l| l.trim_start_matches('-').trim().to_string())
            .collect()
    } else if lines.is_empty() {
        Vec::new()
    } else {
        vec![lines.join(" ")]
    };
    Prepared {
        segments,
        dialogue,
        italic,
    }
}

/// Put the translated segments back into a subtitle text (inverse of `prepare`).
fn rebuild(prepared: &Prepared, translated: &[String]) -> String {
    trace!("rebuild segments={}", translated.len());
    let text = if prepared.dialogue {
        translated
            .iter()
            .map(|t| format!("- {t}"))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        translated.join(" ")
    };
    if prepared.italic && !text.is_empty() {
        return format!("<i>{text}</i>");
    }
    text
}

impl Translator for LocalTranslator {
    /// Translates all lines of the batch in a single request to the server.
    fn translate_batch(
        &self,
        _summary: &str,
        _prev: &[String],
        lines: &[IndexedLine],
        target_locale: &str,
    ) -> Result<Vec<IndexedLine>> {
        trace!("LocalTranslator::translate_batch lines={}", lines.len());
        let prepared: Vec<Prepared> = lines.iter().map(|l| prepare(&l.text)).collect();
        let flat: Vec<String> = prepared.iter().flat_map(|p| p.segments.clone()).collect();
        let mut translated = self
            .translate_texts(&flat, server_language(target_locale))?
            .into_iter();
        Ok(lines
            .iter()
            .zip(&prepared)
            .map(|(line, p)| {
                let own: Vec<String> = translated.by_ref().take(p.segments.len()).collect();
                IndexedLine {
                    index: line.index,
                    text: rebuild(p, &own),
                }
            })
            .collect())
    }

    /// The offline backend has no glossary step, so the summary is empty.
    fn build_glossary(&self, _sample: &[String]) -> Result<String> {
        trace!("LocalTranslator::build_glossary: skipped for offline backend");
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::MockServer;

    /// Plain single-line text is sent as is and rebuilt unchanged.
    #[test]
    fn prepares_single_line() {
        let p = prepare("Hello there");
        assert_eq!(p.segments, vec!["Hello there"]);
        assert_eq!(rebuild(&p, &["Olá".to_string()]), "Olá");
    }

    /// A sentence broken in two lines is joined so it is translated as a whole.
    #[test]
    fn joins_broken_sentence() {
        let p = prepare("I was going to say\nthat you are late");
        assert_eq!(p.segments, vec!["I was going to say that you are late"]);
    }

    /// Two speakers keep two lines and their dashes.
    #[test]
    fn keeps_dialogue_lines() {
        let p = prepare("- Hi\n- Hello");
        assert_eq!(p.segments, vec!["Hi", "Hello"]);
        assert_eq!(rebuild(&p, &["Oi".into(), "Olá".into()]), "- Oi\n- Olá");
    }

    /// Italic wrapping is removed for the server and restored afterwards.
    #[test]
    fn restores_italics() {
        let p = prepare("<i>Flight 451</i>");
        assert_eq!(p.segments, vec!["Flight 451"]);
        assert_eq!(rebuild(&p, &["Voo 451".to_string()]), "<i>Voo 451</i>");
    }

    /// Empty text sends nothing and stays empty (no crash on blank lines).
    #[test]
    fn empty_text_stays_empty() {
        let p = prepare("  \n ");
        assert!(p.segments.is_empty());
        assert_eq!(rebuild(&p, &[]), "");
    }

    /// pt-BR is mapped to "pb" (Brazilian model); other locales use their base code.
    #[test]
    fn maps_locale() {
        assert_eq!(server_language("pt-BR"), "pb");
        assert_eq!(server_language("pt-PT"), "pt");
        assert_eq!(server_language("fr"), "fr");
    }

    fn lines() -> Vec<IndexedLine> {
        vec![
            IndexedLine {
                index: 7,
                text: "- Hi\n- Hello".into(),
            },
            IndexedLine {
                index: 8,
                text: "<i>Bye</i>".into(),
            },
        ]
    }

    /// Happy path: one request carries every segment and the answers go back
    /// to the right SRT indices.
    #[test]
    fn translates_batch_with_server() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(httpmock::Method::POST)
                .path("/translate")
                .body_contains("\"target\":\"pb\"");
            then.status(200)
                .json_body(json!({"translatedText": ["Oi", "Olá", "Tchau"]}));
        });
        let tr = LocalTranslator::new(Some(server.base_url()), None).unwrap();
        let out = tr.translate_batch("", &[], &lines(), "pt-BR").unwrap();
        m.assert();
        assert_eq!(
            out[0],
            IndexedLine {
                index: 7,
                text: "- Oi\n- Olá".into()
            }
        );
        assert_eq!(
            out[1],
            IndexedLine {
                index: 8,
                text: "<i>Tchau</i>".into()
            }
        );
    }

    /// If the server answers fewer items than we sent we must fail loudly,
    /// not shift translations onto the wrong lines.
    #[test]
    fn mismatched_count_is_an_error() {
        let server = MockServer::start();
        let _m = server.mock(|when, then| {
            when.method(httpmock::Method::POST).path("/translate");
            then.status(200)
                .json_body(json!({"translatedText": ["Oi"]}));
        });
        let tr = LocalTranslator::new(Some(server.base_url()), None).unwrap();
        assert!(tr.translate_batch("", &[], &lines(), "pt-BR").is_err());
    }

    /// A server error status is reported with its status instead of a parse failure.
    #[test]
    fn server_error_is_reported() {
        let server = MockServer::start();
        let _m = server.mock(|when, then| {
            when.method(httpmock::Method::POST).path("/translate");
            then.status(500)
                .json_body(json!({"error": "model missing"}));
        });
        let tr = LocalTranslator::new(Some(server.base_url()), None).unwrap();
        let err = tr.translate_batch("", &[], &lines(), "pt-BR").unwrap_err();
        assert!(err.to_string().contains("500"));
    }

    /// With nothing listening the error tells the user which URL failed.
    #[test]
    fn unreachable_server_has_clear_error() {
        let tr = LocalTranslator::new(Some("http://127.0.0.1:9".into()), None).unwrap();
        let err = tr.translate_batch("", &[], &lines(), "pt-BR").unwrap_err();
        assert!(err.to_string().contains("not reachable"));
    }

    /// The chosen engine is sent to the server, and an unknown engine name is
    /// rejected up front instead of failing on the first request.
    #[test]
    fn engine_is_sent_and_validated() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(httpmock::Method::POST)
                .path("/translate")
                .body_contains("\"engine\":\"opus-big\"");
            then.status(200)
                .json_body(json!({"translatedText": ["Oi", "Olá", "Tchau"]}));
        });
        let tr = LocalTranslator::new(Some(server.base_url()), Some("opus-big".into())).unwrap();
        tr.translate_batch("", &[], &lines(), "pt-BR").unwrap();
        m.assert();
        assert!(LocalTranslator::new(None, Some("magic".into())).is_err());
        assert_eq!(
            LocalTranslator::new(None, Some(" ".into())).unwrap().engine,
            "argos"
        );
    }

    /// The glossary step is a no-op returning an empty summary.
    #[test]
    fn glossary_is_empty() {
        let tr = LocalTranslator::new(None, None).unwrap();
        assert_eq!(tr.build_glossary(&["x".into()]).unwrap(), "");
    }
}
