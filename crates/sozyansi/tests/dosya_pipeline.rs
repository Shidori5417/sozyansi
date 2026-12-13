//! Sahte (mock) ASR arka ucuyla uçtan uca `dosya` boru hattı ve CLI entegrasyon testi.

use std::path::Path;
use std::process::Command;

use hound::{SampleFormat, WavSpec, WavWriter};
use sozyansi::runner::{SessionOptions, run_wav_file};
use sozyansi_asr::MockTranscriber;

fn push_silence<W: std::io::Write + std::io::Seek>(writer: &mut WavWriter<W>, secs: f32) {
    let frames = (48_000.0 * secs) as usize;
    for _ in 0..frames {
        writer.write_sample(0i16).unwrap();
        writer.write_sample(0i16).unwrap();
    }
}

fn push_tone<W: std::io::Write + std::io::Seek>(writer: &mut WavWriter<W>, secs: f32, freq: f32) {
    let frames = (48_000.0 * secs) as usize;
    for i in 0..frames {
        let t = i as f32 / 48_000.0;
        let val =
            (0.35 * (2.0 * std::f32::consts::PI * freq * t).sin() * i16::MAX as f32).round() as i16;
        writer.write_sample(val).unwrap();
        writer.write_sample(val).unwrap();
    }
}

fn write_48k_stereo_speech_wav(path: &Path) {
    let spec = WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec).unwrap();

    push_silence(&mut writer, 0.35);
    push_tone(&mut writer, 0.85, 440.0);
    push_silence(&mut writer, 1.10);
    push_tone(&mut writer, 0.95, 587.33);
    push_silence(&mut writer, 0.50);

    writer.finalize().unwrap();
}

#[test]
fn end_to_end_dosya_pipeline_with_mock_asr_exports_srt_vtt_and_md() {
    let dir = tempfile::tempdir().unwrap();
    let wav_path = dir.path().join("ornek_48k_stereo.wav");
    write_48k_stereo_speech_wav(&wav_path);

    for (ext, check_str) in [
        ("srt", "00:00:00,"),
        ("vtt", "WEBVTT"),
        ("md", "# SözYansı Oturum Notları"),
    ] {
        let out_path = dir.path().join(format!("cikti.{ext}"));
        let opts = SessionOptions {
            model_path: None,
            server_url: "http://127.0.0.1:8178".into(),
            language: Some("en".into()),
            output_path: Some(out_path.clone()),
            plain_stdout: true,
            use_mock: true,
            vad_threshold_db: -42.0,
            silence_ms: 450,
            max_slice_ms: 10_000,
            translate_to: None,
        };

        let mock = Box::new(MockTranscriber::with_responses([
            "First local sentence.",
            "Second local sentence.",
        ]));

        let summary = run_wav_file(&wav_path, &opts, Some(mock)).unwrap();
        assert_eq!(summary.chunks_processed, 2);
        assert_eq!(summary.merged_segments.len(), 2);
        assert_eq!(summary.merged_segments[0].text, "First local sentence.");
        assert_eq!(summary.merged_segments[1].text, "Second local sentence.");

        let exported = std::fs::read_to_string(&out_path).unwrap();
        assert!(exported.contains(check_str));
        assert!(exported.contains("First local sentence."));
        assert!(exported.contains("Second local sentence."));
    }
}

#[test]
fn cli_dosya_sahte_runs_and_writes_srt() {
    let dir = tempfile::tempdir().unwrap();
    let wav_path = dir.path().join("cli_test.wav");
    let srt_path = dir.path().join("cli_out.srt");
    write_48k_stereo_speech_wav(&wav_path);

    let bin = env!("CARGO_BIN_EXE_sozyansi");
    let output = Command::new(bin)
        .args([
            "dosya",
            wav_path.to_str().unwrap(),
            "--sahte",
            "--duz",
            "--cikti",
            srt_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "CLI basarisiz: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("[örnek konuşma #1]"));
    assert!(stdout.contains("[örnek konuşma #2]"));
    // Her segment düz çıktıda yalnızca bir kez yazdırılmalı.
    assert_eq!(stdout.matches("[örnek konuşma #1]").count(), 1, "{stdout}");
    assert_eq!(stdout.matches("[örnek konuşma #2]").count(), 1, "{stdout}");

    let srt = std::fs::read_to_string(&srt_path).unwrap();
    assert!(srt.contains("1\n"));
    assert!(srt.contains("2\n"));
}
