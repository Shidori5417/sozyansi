//! SözYansı çekirdek ses işleme, VAD dilimleme, zaman damgalı segment ve dışa aktarma kütüphanesi.

pub mod export;
pub mod pipeline;
pub mod resampler;
pub mod segment;
pub mod vad;
pub mod wav;

use thiserror::Error;

/// Whisper uyumlu hedef örnekleme hızı (16 kHz).
pub const TARGET_SAMPLE_RATE: u32 = 16_000;
/// Whisper uyumlu hedef kanal sayısı (mono).
pub const TARGET_CHANNELS: usize = 1;

/// Çekirdek boru hattı hataları.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("Geçersiz ses formatı: {0}")]
    InvalidAudioFormat(String),

    #[error("WAV okuma/yazma hatası: {0}")]
    Wav(#[from] hound::Error),

    #[error("G/Ç hatası: {0}")]
    Io(#[from] std::io::Error),

    #[error("Transkripsiyon hatası: {0}")]
    Transcription(String),

    #[error("Kanal kapandı: {0}")]
    ChannelClosed(String),
}
