//! Harici `whisper.cpp` `whisper-server` HTTP uç noktasına istek atan ASR arka ucu.
//!
//! Intel Arc A750 gibi Vulkan/SYCL hızlandırmalı sistemlerde harici `whisper-server`
//! süreciyle (`-DGGML_VULKAN=1`) haberleşerek saf Rust derlemesiyle tam GPU
//! çıkarımı sağlar.

use std::io::Read;
use std::time::Duration;

use reqwest::blocking::{Client, multipart};
use serde::Deserialize;
use sozyansi_core::wav::encode_wav_16k_mono_i16;

use crate::{AsrError, AsrSegment, TranscribeOptions, Transcriber};

/// `whisper-server` HTTP istemcisi yapılandırması.
#[derive(Debug, Clone)]
pub struct WhisperServerConfig {
    /// Sunucu taban adresi (ör. `http://127.0.0.1:8178`).
    pub base_url: String,
    /// İstek zaman aşımı.
    pub timeout: Duration,
    /// İsteğe bağlı sıcaklık parametresi.
    pub temperature: f32,
}

impl Default for WhisperServerConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8178".into(),
            timeout: Duration::from_secs(30),
            temperature: 0.0,
        }
    }
}

/// `whisper-server` `/inference` uç noktasına 16 kHz mono WAV gönderen arka uç.
pub struct WhisperServerTranscriber {
    client: Client,
    cfg: WhisperServerConfig,
}

impl WhisperServerTranscriber {
    pub fn new(cfg: WhisperServerConfig) -> Result<Self, AsrError> {
        let client = Client::builder()
            .timeout(cfg.timeout)
            .build()
            .map_err(|e| AsrError::Http(format!("HTTP istemcisi kurulamadı: {e}")))?;
        Ok(Self { client, cfg })
    }

    /// Sunucunun erişilebilir olup olmadığını kontrol eder.
    pub fn health_check(&self) -> Result<(), AsrError> {
        let url = format!("{}/", self.cfg.base_url.trim_end_matches('/'));
        let resp = self
            .client
            .get(&url)
            .send()
            .map_err(|e| AsrError::Http(format!("whisper-server erişilemedi ({url}): {e}")))?;
        if resp.status().is_success() || resp.status().as_u16() == 404 {
            Ok(())
        } else {
            Err(AsrError::Http(format!(
                "whisper-server beklenmeyen durum döndürdü: {}",
                resp.status()
            )))
        }
    }
}

#[derive(Debug, Deserialize)]
struct ServerVerboseResponse {
    #[serde(default)]
    text: String,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    segments: Vec<ServerSegment>,
}

#[derive(Debug, Deserialize)]
struct ServerSegment {
    #[serde(default)]
    start: f64,
    #[serde(default)]
    end: f64,
    #[serde(default)]
    text: String,
}

impl Transcriber for WhisperServerTranscriber {
    fn name(&self) -> &str {
        "whisper-server"
    }

    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        opts: &TranscribeOptions,
    ) -> Result<Vec<AsrSegment>, AsrError> {
        if samples_16k_mono.is_empty() {
            return Ok(Vec::new());
        }
        let wav_bytes = encode_wav_16k_mono_i16(samples_16k_mono)?;
        let file_part = multipart::Part::bytes(wav_bytes)
            .file_name("chunk.wav")
            .mime_str("audio/wav")
            .map_err(|e| AsrError::Http(e.to_string()))?;

        let mut form = multipart::Form::new()
            .part("file", file_part)
            .text("response_format", "verbose_json")
            .text("temperature", format!("{:.2}", self.cfg.temperature));

        if let Some(lang) = opts.language.as_deref().filter(|l| !l.is_empty()) {
            form = form.text("language", lang.to_string());
        }
        if let Some(prompt) = opts.prompt.as_deref().filter(|p| !p.is_empty()) {
            form = form.text("prompt", prompt.to_string());
        }

        let url = format!("{}/inference", self.cfg.base_url.trim_end_matches('/'));
        let resp = self
            .client
            .post(&url)
            .multipart(form)
            .timeout(opts.timeout)
            .send()
            .map_err(|e| AsrError::Http(format!("whisper-server isteği başarısız ({url}): {e}")))?;

        let status = resp.status();
        if !status.is_success() {
            let body = read_error_body(resp);
            return Err(AsrError::Http(format!(
                "whisper-server hata kodu {status}: {body}"
            )));
        }

        let parsed: ServerVerboseResponse = resp
            .json()
            .map_err(|e| AsrError::Inference(format!("JSON yanıtı ayrıştırılamadı: {e}")))?;

        Ok(convert_server_response(parsed, opts.language.clone()))
    }
}

/// Hata gövdesinin hata mesajına alınacak azami uzunluğu (bayt).
const MAKS_HATA_GOVDESI: u64 = 4096;

/// Hata gövdesini en çok `MAKS_HATA_GOVDESI` bayt okur; fazlası atılır ve kırpıldığı belirtilir.
fn read_error_body(mut resp: impl Read) -> String {
    let mut buf = Vec::new();
    let _ = (&mut resp)
        .take(MAKS_HATA_GOVDESI + 1)
        .read_to_end(&mut buf);
    let kirpildi = buf.len() as u64 > MAKS_HATA_GOVDESI;
    buf.truncate(MAKS_HATA_GOVDESI as usize);
    let mut metin = String::from_utf8_lossy(&buf).into_owned();
    if kirpildi {
        metin.push_str("… (kırpıldı)");
    }
    metin
}

fn convert_server_response(
    parsed: ServerVerboseResponse,
    fallback_lang: Option<String>,
) -> Vec<AsrSegment> {
    let lang = parsed.language.or(fallback_lang);
    if !parsed.segments.is_empty() {
        return parsed
            .segments
            .into_iter()
            .filter_map(|s| {
                let text = s.text.trim().to_string();
                if text.is_empty() {
                    return None;
                }
                let start_ms = (s.start.max(0.0) * 1000.0).round() as u64;
                let end_ms = (s.end.max(s.start) * 1000.0).round() as u64;
                Some(AsrSegment {
                    start_ms,
                    end_ms,
                    text,
                    language: lang.clone(),
                })
            })
            .collect();
    }

    let trimmed = parsed.text.trim();
    if trimmed.is_empty() {
        Vec::new()
    } else {
        vec![AsrSegment {
            start_ms: 0,
            end_ms: 0,
            text: trimmed.to_string(),
            language: lang,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn posts_multipart_wav_and_parses_verbose_json() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server_thread = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let mut total = 0usize;
            // Başlık ve küçük WAV gövdesini oku.
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            loop {
                match stream.read(&mut buf[total..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        total += n;
                        let s = String::from_utf8_lossy(&buf[..total]);
                        if s.contains("response_format") && s.contains("RIFF") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let req_text = String::from_utf8_lossy(&buf[..total]);
            assert!(req_text.starts_with("POST /inference "));
            assert!(req_text.contains("multipart/form-data"));

            let body = r#"{"text":"Hello Arc","language":"en","segments":[{"start":0.1,"end":1.4,"text":" Hello Arc"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let mut backend = WhisperServerTranscriber::new(WhisperServerConfig {
            base_url: format!("http://{addr}"),
            ..Default::default()
        })
        .unwrap();

        let samples = vec![0.1f32; 1600];
        let segs = backend
            .transcribe(&samples, &TranscribeOptions::default())
            .unwrap();
        server_thread.join().unwrap();

        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "Hello Arc");
        assert_eq!(segs[0].start_ms, 100);
        assert_eq!(segs[0].end_ms, 1400);
    }

    #[test]
    fn error_body_is_capped() {
        let kisa = read_error_body(std::io::Cursor::new("kısa hata".as_bytes().to_vec()));
        assert_eq!(kisa, "kısa hata");

        let uzun = read_error_body(std::io::Cursor::new(vec![b'x'; 100_000]));
        assert!(uzun.len() < 4096 + 64, "{} bayt", uzun.len());
        assert!(uzun.ends_with("(kırpıldı)"));

        // Tam sınırdaki gövde kırpılmış sayılmaz.
        let tam = read_error_body(std::io::Cursor::new(vec![b'y'; 4096]));
        assert_eq!(tam.len(), 4096);
    }
}
