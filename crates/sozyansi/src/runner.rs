//! WAV dosya işleme ve canlı PipeWire yakalama akışı yürütücüsü.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sozyansi_asr::server::{WhisperServerConfig, WhisperServerTranscriber};
use sozyansi_asr::{
    AsrPipelineAdapter, MockTranscriber, TranscribeOptions, Transcriber, Translator,
};
use sozyansi_capture::{
    CAPTURE_CHANNELS, CAPTURE_SAMPLE_RATE, CaptureConfig, CaptureEvent, CaptureSession,
    CaptureTarget,
};
use sozyansi_core::export::{ExportMetadata, export_to_path};
use sozyansi_core::pipeline::{AudioPipeline, PipelineConfig, PipelineEvent, PipelineSummary};
use sozyansi_core::segment::MergeConfig;
use sozyansi_core::vad::{EnergyVad, EnergyVadConfig, SlicerConfig};
use sozyansi_core::wav::read_wav_f32;

use crate::tui::{DisplayState, SubtitleUi};

/// Ortak ses ve ASR oturum ayarları.
#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub model_path: Option<PathBuf>,
    pub server_url: String,
    pub language: Option<String>,
    pub output_path: Option<PathBuf>,
    pub plain_stdout: bool,
    pub use_mock: bool,
    pub vad_threshold_db: f32,
    pub silence_ms: u64,
    pub max_slice_ms: u64,
    pub translate_to: Option<String>,
}

/// Yapılandırılmış seçeneklere göre ASR arka ucunu oluşturur.
pub fn build_transcriber(opts: &SessionOptions) -> Result<Box<dyn Transcriber>> {
    if opts.use_mock {
        return Ok(Box::new(MockTranscriber::default()));
    }

    #[cfg(feature = "whisper-rs")]
    if let Some(model) = opts.model_path.as_deref() {
        let local =
            sozyansi_asr::local::WhisperRsTranscriber::load(model, cfg!(feature = "vulkan"), None)
                .context("Gömülü whisper-rs modeli yüklenemedi")?;
        return Ok(Box::new(local));
    }

    let server = WhisperServerTranscriber::new(WhisperServerConfig {
        base_url: opts.server_url.clone(),
        ..Default::default()
    })
    .context("whisper-server istemcisi başlatılamadı")?;

    // Sunucu kapalıyken oturumu başlatmak her dilim için ayrı (30 sn'ye varan) zaman aşımı
    // uyarısı üretir; bunun yerine başlangıçta net bir hatayla çık.
    if let Err(hata) = server.health_check() {
        if let Some(model) = opts.model_path.as_deref() {
            bail!(
                "Gömülü `whisper-rs` özelliği bu derlemede kapalı ve `{}` adresinde çalışan bir `whisper-server` bulunamadı.\n\
                 Çözüm 1 (önerilen, Intel Arc Vulkan): `whisper-server -m {} --port 8178` başlatın.\n\
                 Çözüm 2: `cargo build --release --features vulkan` ile derleyin.",
                opts.server_url,
                model.display()
            );
        }
        bail!(
            "`{}` adresinde çalışan bir `whisper-server` bulunamadı ({hata}).\n\
             `whisper-server -m <model.bin> --port 8178` ile başlatın ya da `--sunucu` ile adresi verin.",
            opts.server_url
        );
    }

    Ok(Box::new(server))
}

/// `--cevir` istendiğinde kullanıcıya gösterilecek uyarı.
///
/// Çeviri arka ucu henüz yok (`NoopTranslator` her segmentte hata verir); uyarı olmazsa
/// kullanıcı sessizce çevirisiz çıktı alırdı.
pub fn translation_warning(opts: &SessionOptions) -> Option<String> {
    opts.translate_to.as_deref().map(|lang| {
        format!(
            "--cevir {lang} istendi ancak çeviri arka ucu henüz etkin değil; çıktı çevirisiz olacak"
        )
    })
}

fn build_adapter(
    transcriber: Box<dyn Transcriber>,
    opts: &SessionOptions,
) -> Box<dyn sozyansi_core::pipeline::SpeechTranscriber> {
    let asr_opts = TranscribeOptions {
        language: opts.language.clone(),
        ..Default::default()
    };
    let adapter = AsrPipelineAdapter::new(transcriber, asr_opts);
    if let Some(target_lang) = opts.translate_to.as_deref() {
        let translator: Box<dyn Translator> = Box::new(sozyansi_asr::NoopTranslator);
        Box::new(adapter.with_translator(translator, target_lang))
    } else {
        Box::new(adapter)
    }
}

/// Bir WAV dosyasını canlı akışla aynı `sozyansi-core` boru hattından geçirir.
pub fn run_wav_file(
    wav_path: &Path,
    opts: &SessionOptions,
    transcriber_override: Option<Box<dyn Transcriber>>,
) -> Result<PipelineSummary> {
    let (samples, info) = read_wav_f32(wav_path)
        .with_context(|| format!("WAV dosyası okunamadı: {}", wav_path.display()))?;

    let transcriber = match transcriber_override {
        Some(t) => t,
        None => build_transcriber(opts)?,
    };
    let backend_label = transcriber.name().to_string();

    let vad = Box::new(EnergyVad::new(EnergyVadConfig {
        threshold_db: opts.vad_threshold_db,
        ..Default::default()
    }));
    let slicer_cfg = SlicerConfig {
        silence_hangover_ms: opts.silence_ms,
        max_slice_ms: opts.max_slice_ms,
        ..Default::default()
    };
    let pipe_cfg = PipelineConfig {
        input_sample_rate: info.sample_rate,
        input_channels: info.channels as usize,
        channel_capacity: 32,
        merge: MergeConfig::default(),
    };

    let mut pipeline =
        AudioPipeline::start(pipe_cfg, vad, slicer_cfg, build_adapter(transcriber, opts))
            .context("Ses boru hattı başlatılamadı")?;

    let mut ui = SubtitleUi::start(opts.plain_stdout)?;
    let mut display = DisplayState::new(
        wav_path.display().to_string(),
        backend_label,
        opts.language.clone().unwrap_or_else(|| "auto".into()),
    );
    display.status_text = format!("{} Hz {} ch işleniyor", info.sample_rate, info.channels);
    if let Some(uyari) = translation_warning(opts) {
        ui.on_warning(&mut display, uyari);
    }

    // Dosyayı 100 ms'lik bloklar halinde besleyerek canlı akış davranışını birebir uygula.
    let block_samples =
        ((info.sample_rate as usize * info.channels as usize) / 10).max(info.channels as usize);
    for chunk in samples.chunks(block_samples) {
        pipeline.push_interleaved(chunk)?;
        for ev in pipeline.drain_events() {
            handle_pipeline_event(&mut ui, &mut display, ev);
        }
        let _ = ui.tick_and_draw(&mut display);
    }

    let summary = pipeline.finish()?;
    for ev in Vec::<PipelineEvent>::new() {
        handle_pipeline_event(&mut ui, &mut display, ev);
    }

    // Düz modda henüz yazdırılmamış kalan segmentleri bas.
    if matches!(ui, SubtitleUi::Plain) {
        for seg in &summary.raw_segments {
            if !display.segments.iter().any(|s| s.id == seg.id) {
                ui.on_segment(&mut display, seg.clone());
            }
        }
    }

    drop(ui);

    export_if_requested(
        opts.output_path.as_deref(),
        &summary,
        &wav_path.display().to_string(),
        opts.language.clone(),
    )?;

    Ok(summary)
}

/// PipeWire üzerinden canlı sistem/uygulama sesini yakalar ve altyazı üretir.
pub fn run_live_capture(target: CaptureTarget, opts: &SessionOptions) -> Result<PipelineSummary> {
    let transcriber = build_transcriber(opts)?;
    let backend_label = transcriber.name().to_string();

    let cap_cfg = CaptureConfig {
        target: target.clone(),
        sample_rate: CAPTURE_SAMPLE_RATE,
        channels: CAPTURE_CHANNELS,
        ..Default::default()
    };
    let (mut session, mut consumer, cap_events) =
        CaptureSession::start(cap_cfg).context("PipeWire yakalama başlatılamadı")?;

    let vad = Box::new(EnergyVad::new(EnergyVadConfig {
        threshold_db: opts.vad_threshold_db,
        ..Default::default()
    }));
    let slicer_cfg = SlicerConfig {
        silence_hangover_ms: opts.silence_ms,
        max_slice_ms: opts.max_slice_ms,
        ..Default::default()
    };
    let pipe_cfg = PipelineConfig {
        input_sample_rate: CAPTURE_SAMPLE_RATE,
        input_channels: CAPTURE_CHANNELS as usize,
        channel_capacity: 16,
        merge: MergeConfig::default(),
    };
    let mut pipeline =
        AudioPipeline::start(pipe_cfg, vad, slicer_cfg, build_adapter(transcriber, opts))
            .context("Ses boru hattı başlatılamadı")?;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_sig = stop.clone();
    let _ = ctrlc::set_handler(move || {
        stop_sig.store(true, Relaxed);
    });

    let source_label = match &target {
        CaptureTarget::DefaultMonitor => "Varsayılan Çıkış Monitörü".into(),
        CaptureTarget::Application(app) => format!("Uygulama: {app}"),
    };

    let mut ui = SubtitleUi::start(opts.plain_stdout)?;
    let mut display = DisplayState::new(
        source_label.clone(),
        backend_label,
        opts.language.clone().unwrap_or_else(|| "auto".into()),
    );
    display.status_text = "PipeWire bekleniyor".into();
    if let Some(uyari) = translation_warning(opts) {
        ui.on_warning(&mut display, uyari);
    }

    let mut pcm_scratch = Vec::with_capacity(16_384);
    while !stop.load(Relaxed) {
        pcm_scratch.clear();
        let read = consumer.drain_into(&mut pcm_scratch, 16_384);
        if read > 0 {
            pipeline.push_interleaved(&pcm_scratch)?;
        }

        while let Ok(ev) = cap_events.try_recv() {
            match ev {
                CaptureEvent::Connected(desc) => {
                    display.status_text = format!("Bağlı: {desc}");
                }
                CaptureEvent::Waiting(q) => {
                    display.status_text = format!("Uygulama bekleniyor: {q}");
                }
                CaptureEvent::Error(e) => ui.on_warning(&mut display, e),
                CaptureEvent::Fatal(e) => {
                    ui.on_warning(&mut display, e);
                    stop.store(true, Relaxed);
                }
                CaptureEvent::Nodes(_) => {}
            }
        }

        for ev in pipeline.drain_events() {
            handle_pipeline_event(&mut ui, &mut display, ev);
        }

        if ui.tick_and_draw(&mut display)? {
            break;
        }

        if read == 0 {
            thread::sleep(Duration::from_millis(20));
        }
    }

    session.shutdown();
    let summary = pipeline.finish()?;
    if matches!(ui, SubtitleUi::Plain) {
        for seg in &summary.raw_segments {
            if !display.segments.iter().any(|s| s.id == seg.id) {
                ui.on_segment(&mut display, seg.clone());
            }
        }
    }
    drop(ui);

    export_if_requested(
        opts.output_path.as_deref(),
        &summary,
        &source_label,
        opts.language.clone(),
    )?;

    Ok(summary)
}

fn handle_pipeline_event(ui: &mut SubtitleUi, display: &mut DisplayState, ev: PipelineEvent) {
    match ev {
        PipelineEvent::SliceQueued { .. } => {}
        PipelineEvent::Segment(seg) => ui.on_segment(display, seg),
        PipelineEvent::Warning(msg) => ui.on_warning(display, msg),
    }
}

fn export_if_requested(
    output_path: Option<&Path>,
    summary: &PipelineSummary,
    source: &str,
    language: Option<String>,
) -> Result<()> {
    let Some(path) = output_path else {
        return Ok(());
    };
    let meta = ExportMetadata {
        title: "SözYansı Oturum Notları".into(),
        source: source.to_string(),
        language,
    };
    let fmt = export_to_path(path, &summary.merged_segments, &meta)
        .with_context(|| format!("Çıktı dosyası yazılamadı: {}", path.display()))?;
    eprintln!(
        "Dışa aktarıldı ({fmt:?}, {} segment): {}",
        summary.merged_segments.len(),
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(url: &str) -> SessionOptions {
        SessionOptions {
            model_path: None,
            server_url: url.into(),
            language: None,
            output_path: None,
            plain_stdout: true,
            use_mock: false,
            vad_threshold_db: -42.0,
            silence_ms: 450,
            max_slice_ms: 10_000,
            translate_to: None,
        }
    }

    #[test]
    fn cevir_istenirse_uyari_uretilir() {
        let mut o = opts("http://127.0.0.1:1");
        assert!(translation_warning(&o).is_none());
        o.translate_to = Some("tr".into());
        let uyari = translation_warning(&o).unwrap();
        assert!(uyari.contains("--cevir tr"));
        assert!(uyari.contains("çevirisiz"));
    }

    #[test]
    fn kapali_sunucuda_model_verilmese_de_baslangicta_hata_verir() {
        // 127.0.0.1:1 dinlenmiyor: bağlantı hemen reddedilir.
        let Err(hata) = build_transcriber(&opts("http://127.0.0.1:1")) else {
            panic!("kapalı sunucuda hata beklenirdi");
        };
        assert!(hata.to_string().contains("whisper-server"), "{hata}");
    }

    #[test]
    fn sahte_arka_uc_sunucu_kontrolu_yapmaz() {
        let mut o = opts("http://127.0.0.1:1");
        o.use_mock = true;
        assert!(build_transcriber(&o).is_ok());
    }
}
