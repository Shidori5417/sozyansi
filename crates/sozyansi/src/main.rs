//! SözYansı CLI giriş noktası.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use sozyansi::runner::{SessionOptions, run_live_capture, run_wav_file};
use sozyansi_capture::{CaptureTarget, list_audio_nodes};

#[derive(Debug, Parser)]
#[command(
    name = "sozyansi",
    version,
    about = "PipeWire sistem sesinden tamamen yerel, bulutsuz canlı altyazı ve transkript aracı"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Linux PipeWire çıkışını veya bir uygulamanın sesini canlı olarak yazıya döker.
    Dinle {
        /// Yakalanacak uygulama veya düğüm adı (ör. firefox, mpv). Verilmezse varsayılan çıkış monitörü yakalanır.
        #[arg(long)]
        uygulama: Option<String>,

        /// GGML Whisper model dosyası yolu (ör. ggml-base.bin). Yalnızca `whisper-rs` özelliğiyle derlendiyse yüklenir;
        /// aksi halde `whisper-server`e model verilmez, yol yalnızca hata mesajında kullanılır.
        #[arg(long)]
        model: Option<PathBuf>,

        /// Harici whisper-server HTTP adresi.
        #[arg(long, default_value = "http://127.0.0.1:8178")]
        sunucu: String,

        /// Kaynak dil kodu (ör. en, tr, auto).
        #[arg(long, default_value = "en")]
        dil: String,

        /// Oturum sonunda kaydedilecek dosya (.md, .srt veya .vtt).
        #[arg(long)]
        cikti: Option<PathBuf>,

        /// TUI yerine düz satır akışı (stdout) kullan.
        #[arg(long)]
        duz: bool,

        /// Enerji VAD eşiği (dBFS).
        #[arg(long, default_value_t = -42.0, allow_hyphen_values = true)]
        vad_esik_db: f32,

        /// Konuşma dilimini kesmek için sessizlik süresi (ms).
        #[arg(long, default_value_t = 450)]
        sessizlik_ms: u64,

        /// Tek konuşma diliminin azami süresi (ms).
        #[arg(long, default_value_t = 10_000)]
        maks_dilim_ms: u64,

        /// Çeviri hedef dili (ör. tr). Çeviri arka ucu henüz yok: bayrak verilirse uyarı gösterilir, çıktı çevirisiz olur.
        #[arg(long)]
        cevir: Option<String>,
    },

    /// Bir WAV dosyasını canlı akışla aynı boru hattından geçirerek altyazı/not üretir.
    Dosya {
        /// Girdi WAV dosyası yolu.
        wav: PathBuf,

        /// GGML Whisper model dosyası yolu (ör. ggml-base.bin). Yalnızca `whisper-rs` özelliğiyle derlendiyse yüklenir;
        /// aksi halde `whisper-server`e model verilmez, yol yalnızca hata mesajında kullanılır.
        #[arg(long)]
        model: Option<PathBuf>,

        /// Harici whisper-server HTTP adresi.
        #[arg(long, default_value = "http://127.0.0.1:8178")]
        sunucu: String,

        /// Kaynak dil kodu (ör. en, tr, auto).
        #[arg(long, default_value = "en")]
        dil: String,

        /// Çıktı dosyası (.md, .srt veya .vtt).
        #[arg(long)]
        cikti: Option<PathBuf>,

        /// TUI yerine düz satır akışı (stdout) kullan.
        #[arg(long)]
        duz: bool,

        /// Model/sunucu olmadan demo ve test amaçlı sahte ASR arka ucu kullan.
        #[arg(long)]
        sahte: bool,

        /// Enerji VAD eşiği (dBFS).
        #[arg(long, default_value_t = -42.0, allow_hyphen_values = true)]
        vad_esik_db: f32,

        /// Konuşma dilimini kesmek için sessizlik süresi (ms).
        #[arg(long, default_value_t = 450)]
        sessizlik_ms: u64,

        /// Tek konuşma diliminin azami süresi (ms).
        #[arg(long, default_value_t = 10_000)]
        maks_dilim_ms: u64,

        /// Çeviri hedef dili (ör. tr). Çeviri arka ucu henüz yok: bayrak verilirse uyarı gösterilir, çıktı çevirisiz olur.
        #[arg(long)]
        cevir: Option<String>,
    },

    /// Mevcut PipeWire ses çıkışlarını ve çalışan uygulamaları listeler.
    Cihazlar,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Dinle {
            uygulama,
            model,
            sunucu,
            dil,
            cikti,
            duz,
            vad_esik_db,
            sessizlik_ms,
            maks_dilim_ms,
            cevir,
        } => {
            let target = match uygulama {
                Some(app) => CaptureTarget::Application(app),
                None => CaptureTarget::DefaultMonitor,
            };
            let opts = SessionOptions {
                model_path: model,
                server_url: sunucu,
                language: normalize_lang(&dil),
                output_path: cikti,
                plain_stdout: duz,
                use_mock: false,
                vad_threshold_db: vad_esik_db,
                silence_ms: sessizlik_ms,
                max_slice_ms: maks_dilim_ms,
                translate_to: cevir,
            };
            let summary = run_live_capture(target, &opts)?;
            eprintln!(
                "Oturum tamamlandı: {} dilim işlendi, {} segment üretildi.",
                summary.chunks_processed,
                summary.merged_segments.len()
            );
        }
        Command::Dosya {
            wav,
            model,
            sunucu,
            dil,
            cikti,
            duz,
            sahte,
            vad_esik_db,
            sessizlik_ms,
            maks_dilim_ms,
            cevir,
        } => {
            let opts = SessionOptions {
                model_path: model,
                server_url: sunucu,
                language: normalize_lang(&dil),
                output_path: cikti,
                plain_stdout: duz,
                use_mock: sahte,
                vad_threshold_db: vad_esik_db,
                silence_ms: sessizlik_ms,
                max_slice_ms: maks_dilim_ms,
                translate_to: cevir,
            };
            let summary = run_wav_file(&wav, &opts, None)?;
            eprintln!(
                "Dosya işlendi: {} dilim, {} segment.",
                summary.chunks_processed,
                summary.merged_segments.len()
            );
        }
        Command::Cihazlar => {
            let nodes = list_audio_nodes(Duration::from_millis(300))
                .context("PipeWire düğümleri listelenemedi")?;
            if nodes.is_empty() {
                println!("Etkin PipeWire ses çıkışı veya uygulaması bulunamadı.");
            } else {
                for n in nodes {
                    let app = n.app_name.as_deref().unwrap_or("-");
                    println!(
                        "[{}] {} ({}) | uygulama: {}",
                        n.media_class, n.name, n.description, app
                    );
                }
            }
        }
    }

    Ok(())
}

fn normalize_lang(dil: &str) -> Option<String> {
    let trimmed = dil.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        None
    } else {
        Some(trimmed.to_string())
    }
}
