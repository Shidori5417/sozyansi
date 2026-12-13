//! Gömülü `whisper-rs` (`whisper.cpp`) arka ucu (`--features whisper-rs`, opsiyonel `vulkan`).

use std::path::Path;

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::{AsrError, AsrSegment, TranscribeOptions, Transcriber};

/// `whisper.cpp` GGML modelini bellek içinde çalıştıran gömülü ASR arka ucu.
pub struct WhisperRsTranscriber {
    state: WhisperState,
    _ctx: WhisperContext,
    threads: usize,
}

impl WhisperRsTranscriber {
    /// Verilen GGML model dosyasını (`ggml-base.bin` vb.) yükler.
    pub fn load(
        model_path: &Path,
        use_gpu: bool,
        threads: Option<usize>,
    ) -> Result<Self, AsrError> {
        let mut ctx_params = WhisperContextParameters::default();
        ctx_params.use_gpu(cfg!(feature = "vulkan") || use_gpu);

        let ctx = WhisperContext::new_with_params(model_path, ctx_params)
            .map_err(|e| AsrError::ModelLoad(format!("{}: {e}", model_path.display())))?;
        let state = ctx
            .create_state()
            .map_err(|e| AsrError::ModelLoad(format!("Whisper durumu oluşturulamadı: {e}")))?;

        let threads = threads.unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get().min(8))
                .unwrap_or(4)
        });

        Ok(Self {
            state,
            _ctx: ctx,
            threads: threads.max(1),
        })
    }
}

impl Transcriber for WhisperRsTranscriber {
    fn name(&self) -> &str {
        if cfg!(feature = "vulkan") {
            "whisper-rs (vulkan)"
        } else {
            "whisper-rs (cpu)"
        }
    }

    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        opts: &TranscribeOptions,
    ) -> Result<Vec<AsrSegment>, AsrError> {
        if samples_16k_mono.is_empty() {
            return Ok(Vec::new());
        }

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(self.threads as i32);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_translate(false);

        if let Some(lang) = opts
            .language
            .as_deref()
            .filter(|l| !l.is_empty() && *l != "auto")
        {
            params.set_language(Some(lang));
        } else {
            params.set_language(None);
        }

        self.state
            .full(params, samples_16k_mono)
            .map_err(|e| AsrError::Inference(e.to_string()))?;

        let mut out = Vec::new();
        for seg in self.state.as_iter() {
            let text = seg
                .to_str_lossy()
                .map_err(|e| AsrError::Inference(e.to_string()))?
                .trim()
                .to_string();
            if text.is_empty() {
                continue;
            }
            let start_ms = (seg.start_timestamp().max(0) as u64) * 10;
            let end_ms = (seg.end_timestamp().max(0) as u64) * 10;
            out.push(AsrSegment {
                start_ms,
                end_ms,
                text,
                language: opts.language.clone(),
            });
        }
        Ok(out)
    }
}
