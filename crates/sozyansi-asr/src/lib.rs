//! SözYansı otomatik konuşma tanıma (ASR) ve çeviri arka uçları.

#[cfg(feature = "whisper-rs")]
pub mod local;
pub mod server;

use std::collections::VecDeque;
use std::time::Duration;

use sozyansi_core::CoreError;
use sozyansi_core::pipeline::SpeechTranscriber;
use sozyansi_core::segment::TranscriptSegment;
use sozyansi_core::vad::SpeechChunk;
use thiserror::Error;

/// ASR ve çeviri katmanı hataları.
#[derive(Debug, Error)]
pub enum AsrError {
    #[error("Çekirdek ses hatası: {0}")]
    Core(#[from] CoreError),

    #[error("HTTP/sunucu hatası: {0}")]
    Http(String),

    #[error("Model yüklenemedi: {0}")]
    ModelLoad(String),

    #[error("Çıkarım hatası: {0}")]
    Inference(String),

    #[error("Çeviri desteklenmiyor: {0}")]
    TranslationUnsupported(String),
}

/// Tek bir transkripsiyon çağrısı için seçenekler.
#[derive(Debug, Clone)]
pub struct TranscribeOptions {
    /// Kaynak dil kodu (ör. `"en"`, `"tr"`, veya otomatik algılama için `None` / `"auto"`).
    pub language: Option<String>,
    /// Whisper'ın kendi EN->EN/metin çevirisi değil, görev bağlamı için ipucu istemi.
    pub prompt: Option<String>,
    /// Sunucu istek zaman aşımı.
    pub timeout: Duration,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        Self {
            language: Some("en".into()),
            prompt: None,
            timeout: Duration::from_secs(30),
        }
    }
}

/// ASR motorundan dönen göreli zaman damgalı segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrSegment {
    /// Dilim başlangıcına göre başlangıç (ms).
    pub start_ms: u64,
    /// Dilim başlangıcına göre bitiş (ms).
    pub end_ms: u64,
    pub text: String,
    pub language: Option<String>,
}

/// Konuşma tanıma arka ucu sözleşmesi (`whisper-server`, `whisper-rs`, `mock`).
pub trait Transcriber: Send {
    fn name(&self) -> &str;

    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        opts: &TranscribeOptions,
    ) -> Result<Vec<AsrSegment>, AsrError>;
}

/// İsteğe bağlı çeviri arka ucu sözleşmesi (ör. EN -> TR).
///
/// Yerel LLM (`arclm` / `llama-server`) veya çevrimdışı NLLB modelleriyle
/// uygulanmak üzere yol haritası için arayüz olarak tanımlanmıştır.
pub trait Translator: Send {
    fn name(&self) -> &str;

    fn translate(&mut self, text: &str, from_lang: &str, to_lang: &str)
    -> Result<String, AsrError>;
}

/// Çeviri yapmayan boş çevirmen (varsayılan).
#[derive(Debug, Default)]
pub struct NoopTranslator;

impl Translator for NoopTranslator {
    fn name(&self) -> &str {
        "noop"
    }

    fn translate(
        &mut self,
        _text: &str,
        _from_lang: &str,
        _to_lang: &str,
    ) -> Result<String, AsrError> {
        Err(AsrError::TranslationUnsupported(
            "EN->TR çeviri arka ucu henüz etkinleştirilmedi (yol haritasında)".into(),
        ))
    }
}

/// Testler ve PipeWire/sunucu olmadan `dosya` akışını doğrulamak için sahte ASR arka ucu.
#[derive(Debug, Default)]
pub struct MockTranscriber {
    canned: VecDeque<String>,
    calls: u64,
}

impl MockTranscriber {
    /// Önceden belirlenmiş metin dizisiyle sahte transkriber oluşturur; sıra tükenirse
    /// dilim numarasına göre deterministik metin üretir.
    pub fn with_responses<I, S>(responses: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            canned: responses.into_iter().map(Into::into).collect(),
            calls: 0,
        }
    }
}

impl Transcriber for MockTranscriber {
    fn name(&self) -> &str {
        "mock"
    }

    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        opts: &TranscribeOptions,
    ) -> Result<Vec<AsrSegment>, AsrError> {
        self.calls += 1;
        let dur_ms =
            ((samples_16k_mono.len() as u64) * 1000) / sozyansi_core::TARGET_SAMPLE_RATE as u64;
        let text = self
            .canned
            .pop_front()
            .unwrap_or_else(|| format!("[örnek konuşma #{}]", self.calls));

        if text.trim().is_empty() {
            return Ok(Vec::new());
        }

        Ok(vec![AsrSegment {
            start_ms: 0,
            end_ms: dur_ms,
            text,
            language: opts.language.clone(),
        }])
    }
}

/// [`Transcriber`] ve isteğe bağlı [`Translator`] nesnelerini `sozyansi-core`
/// boru hattı işçisine bağlayan adaptör.
pub struct AsrPipelineAdapter {
    transcriber: Box<dyn Transcriber>,
    translator: Option<Box<dyn Translator>>,
    options: TranscribeOptions,
    translate_to: Option<String>,
}

impl AsrPipelineAdapter {
    pub fn new(transcriber: Box<dyn Transcriber>, options: TranscribeOptions) -> Self {
        Self {
            transcriber,
            translator: None,
            options,
            translate_to: None,
        }
    }

    pub fn with_translator(
        mut self,
        translator: Box<dyn Translator>,
        target_lang: impl Into<String>,
    ) -> Self {
        self.translator = Some(translator);
        self.translate_to = Some(target_lang.into());
        self
    }
}

impl SpeechTranscriber for AsrPipelineAdapter {
    fn transcribe_chunk(
        &mut self,
        chunk: &SpeechChunk,
    ) -> Result<Vec<TranscriptSegment>, CoreError> {
        let raw = self
            .transcriber
            .transcribe(&chunk.samples, &self.options)
            .map_err(|e| CoreError::Transcription(e.to_string()))?;

        let mut out = Vec::with_capacity(raw.len());
        for seg in raw {
            let translated = if let (Some(tr), Some(to_lang)) =
                (self.translator.as_mut(), self.translate_to.as_deref())
            {
                let from = seg
                    .language
                    .as_deref()
                    .or(self.options.language.as_deref())
                    .unwrap_or("en");
                tr.translate(&seg.text, from, to_lang).ok()
            } else {
                None
            };

            out.push(TranscriptSegment {
                id: 0,
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                text: seg.text,
                translated,
                language: seg.language.or_else(|| self.options.language.clone()),
            });
        }
        Ok(out)
    }
}
