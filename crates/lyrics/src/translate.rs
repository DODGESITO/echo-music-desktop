//! Lyrics translation: Kilo (free, without a key), or with the user's own API key OpenRouter (or
//! any OpenAI-style endpoint), DeepL or Mistral. Port of the Kotlin `LyricsTransformService.translate` and the phone app's
//! AI services (same prompts).

use serde_json::{Value, json};
use std::time::Duration;

pub const DEFAULT_OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    OpenRouter,
    DeepL,
    Mistral,
    /// Free gateway that needs no key, as in the phone app.
    Kilo,
}

const KILO_URL: &str = "https://api.kilo.ai/api/gateway/chat/completions";

/// Free too, and quick: used first for lyrics when the user has not chosen a model.
const KILO_FAST_MODEL: &str = "upstage/solar-mini-4-5-free";

impl Service {
    pub const ALL: [Service; 4] = [
        Service::OpenRouter,
        Service::DeepL,
        Service::Mistral,
        Service::Kilo,
    ];

    pub fn needs_key(self) -> bool {
        self != Service::Kilo
    }

    pub fn id(self) -> &'static str {
        match self {
            Service::OpenRouter => "OPENROUTER",
            Service::DeepL => "DEEPL",
            Service::Mistral => "MISTRAL",
            Service::Kilo => "KILO",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Service::OpenRouter => "OpenRouter",
            Service::DeepL => "DeepL",
            Service::Mistral => "Mistral",
            Service::Kilo => "Kilo (gratis)",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Service::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or(Service::OpenRouter)
    }

    fn default_model(self) -> &'static str {
        match self {
            Service::OpenRouter => "openrouter/free",
            Service::DeepL => "",
            Service::Mistral => "mistral-small-latest",
            Service::Kilo => "kilo-auto/free",
        }
    }
}

pub struct Settings<'a> {
    pub service: Service,
    pub api_key: &'a str,
    /// Target language code ("es", "en", "pt-BR").
    pub language: &'a str,
    pub model: &'a str,
    pub base_url: &'a str,
}

impl Settings<'_> {
    fn missing_key(&self) -> bool {
        self.service.needs_key() && self.api_key.trim().is_empty()
    }

    /// The Authorization header. A key saved for another service is never sent to Kilo.
    fn bearer(&self) -> Option<String> {
        self.service
            .needs_key()
            .then(|| format!("Bearer {}", self.api_key.trim()))
    }

    fn chat_url(&self) -> Result<String, String> {
        let url = match self.service {
            Service::Mistral => "https://api.mistral.ai/v1/chat/completions",
            Service::Kilo => KILO_URL,
            _ if self.base_url.trim().is_empty() => DEFAULT_OPENROUTER_URL,
            _ => self.base_url.trim(),
        };
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Err("La dirección del servicio no es válida.".into());
        }
        Ok(url.to_string())
    }
}

fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// One question to the chosen AI (DeepL only translates). Returns the
/// model's answer text. Used by the AI playlists.
pub fn ask(s: &Settings, system: Option<&str>, user: &str) -> Result<String, String> {
    if s.missing_key() {
        return Err("Falta la clave de IA. Pégala en Ajustes → Traducción de letras.".into());
    }
    if s.service == Service::DeepL {
        return Err(
            "DeepL solo traduce. Para crear playlists elige Kilo, OpenRouter o Mistral en Ajustes."
                .into(),
        );
    }
    let model = if s.model.trim().is_empty() {
        s.service.default_model()
    } else {
        s.model.trim()
    };
    let url = s.chat_url()?;
    let mut messages = Vec::new();
    if let Some(system) = system {
        messages.push(json!({ "role": "system", "content": system }));
    }
    messages.push(json!({ "role": "user", "content": user }));
    let mut body = json!({ "messages": messages });
    if !model.is_empty() {
        body["model"] = Value::from(model);
    }
    let value = post(&agent(120), &url, s.bearer().as_deref(), &body)?;
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| "La IA no devolvió texto.".into())
}

/// The JSON in a model's answer, even inside ```json fences or with text around it.
pub fn parse_json(text: &str) -> Option<Value> {
    let clean = text.replace("```json", "").replace("```", "");
    let clean = clean.trim();
    if let Ok(v) = serde_json::from_str(clean) {
        return Some(v);
    }
    let start = clean.find(['{', '['])?;
    let end = clean.rfind(['}', ']'])?;
    (start < end)
        .then(|| serde_json::from_str(&clean[start..=end]).ok())
        .flatten()
}

/// Translates every line; returns one entry per line (`None` where the service gave nothing).
pub fn translate(lines: &[String], s: &Settings) -> Result<Vec<Option<String>>, String> {
    if s.missing_key() {
        return Err(format!("Falta la clave de {}.", s.service.name()));
    }
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let agent = agent(90);
    let translated = match s.service {
        Service::DeepL => deepl(&agent, lines, s)?,
        Service::OpenRouter | Service::Mistral | Service::Kilo => chat(&agent, lines, s)?,
    };
    Ok((0..lines.len())
        .map(|i| {
            translated
                .get(i)
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
        })
        .collect())
}

fn post(agent: &ureq::Agent, url: &str, auth: Option<&str>, body: &Value) -> Result<Value, String> {
    let mut last = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(attempt));
        }
        let mut request = agent.post(url).header("Content-Type", "application/json");
        if let Some(auth) = auth {
            request = request.header("Authorization", auth);
        }
        let response = request.send(body.to_string());
        let mut response = match response {
            Ok(r) => r,
            Err(e) => {
                last = format!("Sin conexión con el servicio ({e}).");
                continue;
            }
        };
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        if status >= 500 {
            last = format!("El servicio falló (HTTP {status}).");
            continue;
        }
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !(200..300).contains(&status) {
            let message = value["error"]["message"]
                .as_str()
                .or(value["message"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("HTTP {status}"));
            return Err(match status {
                401 | 403 if auth.is_some() => format!("La clave no fue aceptada: {message}"),
                429 if auth.is_none() => {
                    "El servicio gratuito está ocupado. Prueba en un momento.".into()
                }
                _ => format!("No se pudo traducir: {message}"),
            });
        }
        return Ok(value);
    }
    Err(last)
}

fn deepl(agent: &ureq::Agent, lines: &[String], s: &Settings) -> Result<Vec<String>, String> {
    let lang = match s.language.to_lowercase().as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-tw" | "zh-hant" => "ZH".to_string(),
        "en" | "en-us" => "EN-US".into(),
        "en-gb" => "EN-GB".into(),
        "pt" | "pt-pt" => "PT-PT".into(),
        "pt-br" => "PT-BR".into(),
        other => other.chars().take(2).collect::<String>().to_uppercase(),
    };
    let key = s.api_key.trim();
    let url = if key.ends_with(":fx") {
        "https://api-free.deepl.com/v2/translate"
    } else {
        "https://api.deepl.com/v2/translate"
    };
    let body = json!({ "text": lines, "target_lang": lang, "preserve_formatting": true });
    let value = post(agent, url, Some(&format!("DeepL-Auth-Key {key}")), &body)?;
    Ok(value["translations"]
        .as_array()
        .map(|t| {
            t.iter()
                .map(|x| x["text"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default())
}

/// English name of a language code, as the AI prompts expect ("es" → "Spanish").
fn language_name(code: &str) -> String {
    let base = code.split(['-', '_']).next().unwrap_or(code).to_lowercase();
    let name = match base.as_str() {
        "es" => "Spanish",
        "en" => "English",
        "pt" => "Portuguese",
        "fr" => "French",
        "de" => "German",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "hi" => "Hindi",
        "ar" => "Arabic",
        "tr" => "Turkish",
        "pl" => "Polish",
        "nl" => "Dutch",
        "id" => "Indonesian",
        "vi" => "Vietnamese",
        "th" => "Thai",
        _ => return code.to_string(),
    };
    name.to_string()
}

fn chat(agent: &ureq::Agent, lines: &[String], s: &Settings) -> Result<Vec<String>, String> {
    let count = lines.len();
    let text = lines.join("\n");
    let language = language_name(s.language);
    let system = format!(
        "You are a precise lyrics translation assistant. Your output must ALWAYS be a valid JSON array of strings.\n\n\
CRITICAL RULES:\n1. Output ONLY a JSON array: [\"line1\", \"line2\", \"line3\"]\n2. NO explanations, NO questions, NO additional text\n\
3. Each input line maps to exactly one output line\n4. Preserve empty lines as empty strings \"\"\n\
5. Return EXACTLY {count} items in the array\n6. If uncertain, provide best approximation but maintain line count\n\
7. Every line must end up in {language}, also when the original language is very similar to it"
    );
    let user = format!(
        "Translate the following {count} lines to {language}.\n\nIMPORTANT:\n- Provide natural, accurate translation\n\
- Maintain poetic flow and meaning\n- Keep punctuation appropriate for target language\n- Preserve line-by-line structure exactly\n\
- For song lyrics, prioritize singability\n\nInput ({count} lines):\n{text}\n\nOutput MUST be a JSON array with EXACTLY {count} strings."
    );
    let url = s.chat_url()?;
    let mut body = json!({
        "messages": [ { "role": "system", "content": system }, { "role": "user", "content": user } ],
        // Kilo's free models think before answering, and that counts too.
        "max_tokens": count * 100 + if s.service == Service::Kilo { 4000 } else { 0 },
        "temperature": 0.3,
    });
    let mut send = |agent: &ureq::Agent, model: &str| {
        if !model.is_empty() {
            body["model"] = Value::from(model);
        }
        let value = post(agent, &url, s.bearer().as_deref(), &body)?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default();
        parse_array(content)
            .ok_or_else(|| "El servicio no devolvió una traducción válida.".to_string())
    };
    let chosen = s.model.trim();
    if !chosen.is_empty() {
        return send(agent, chosen);
    }
    if s.service == Service::Kilo {
        // Kilo's automatic model thinks for half a minute; this one answers in a second or two.
        match send(&self::agent(12), KILO_FAST_MODEL) {
            Ok(lines) if lines.len() == count => return Ok(lines),
            Ok(lines) => log::info!("{KILO_FAST_MODEL}: {} of {count} lines", lines.len()),
            Err(e) => log::info!("{KILO_FAST_MODEL}: {e}"),
        }
    }
    send(agent, s.service.default_model())
}

/// The JSON array in a model's answer, even inside ```json fences or with text around it.
fn parse_array(content: &str) -> Option<Vec<String>> {
    let content = content.trim();
    let from_json = |s: &str| -> Option<Vec<String>> {
        let v: Value = serde_json::from_str(s).ok()?;
        Some(
            v.as_array()?
                .iter()
                .map(|x| x.as_str().unwrap_or_default().to_string())
                .collect(),
        )
    };
    if let Some(lines) = from_json(content) {
        return Some(lines);
    }
    let (start, end) = (content.find('[')?, content.rfind(']')?);
    if start < end
        && let Some(lines) = from_json(&content[start..=end])
    {
        return Some(lines);
    }
    let lines: Vec<String> = content
        .lines()
        .map(|l| l.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .collect();
    (!lines.is_empty()).then_some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_model_answers() {
        assert_eq!(parse_array(r#"["a", "b"]"#).unwrap(), ["a", "b"]);
        assert_eq!(parse_array("```json\n[\"x\"]\n```").unwrap(), ["x"]);
        assert_eq!(
            parse_array("Sure! [\"uno\", \"\"] done").unwrap(),
            ["uno", ""]
        );
        assert_eq!(language_name("pt-BR"), "Portuguese");
        assert!(
            translate(
                &["hola".into()],
                &Settings {
                    service: Service::DeepL,
                    api_key: " ",
                    language: "en",
                    model: "",
                    base_url: ""
                }
            )
            .is_err()
        );
    }
}
