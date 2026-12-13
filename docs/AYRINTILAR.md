# SözYansı — ayrıntılı belge

Fully local, cloud-free live captioning and post-session transcript tool for Linux PipeWire system/application audio, built in Rust.
Designed for Intel Arc GPUs (via `whisper.cpp` Vulkan backend) and Arch/CachyOS + Hyprland desktops, with offline WAV file processing and Markdown/SRT/VTT export.

---

## Ne yapar?

SözYansı, bilgisayarınızdan çıkan sesi (tarayıcıdaki bir video, toplantı ya da herhangi bir uygulama) buluta hiç veri göndermeden yerel olarak yazıya döker:

- **Sistem ve uygulama sesi yakalama (Linux PipeWire):** Varsayılan ses çıkışının monitörünü (`sozyansi dinle`) veya belirli bir uygulamayı (`--uygulama firefox`) yakalar. Gerçek zamanlı PipeWire ses thread'i `rtrb` kilitsiz halka tamponu kullanır; bellek ayırma veya kilit alma yapmaz.
- **Akışlı ses boru hattı (`sozyansi-core`):** Gelen 48 kHz stereo PCM verisini pencereli sinc filtresiyle 16 kHz mono biçimine dönüştürür; enerji tabanlı VAD (ve isteğe bağlı `SileroPredictor` arayüzü) ile sessizlikte keserek azami ~10 saniyelik konuşma dilimleri üretir ve sınırlı kanal üzerinden transkripsiyon işçisine aktarır.
- **Esnek yerel ASR (`sozyansi-asr`):**
  - `whisper-server` HTTP arka ucu (varsayılan, saf Rust derlenir; Intel Arc A750 üzerinde `-DGGML_VULKAN=1` ile derlenmiş `whisper.cpp` sunucusuyla tam GPU hızlandırma).
  - Gömülü `whisper-rs` arka ucu (`--features whisper-rs` ve opsiyonel `--features vulkan`).
  - Test ve demo için `MockTranscriber` (`--sahte`).
- **Canlı TUI ve dışa aktarma:** Terminalde `ratatui` canlı altyazı akışı (veya `--duz` ile düz stdout), oturum sonunda ise `.md`, `.srt` veya `.vtt` çıktısı üretir.
- **WAV dosya modu (`sozyansi dosya`):** PipeWire olmadan aynı yeniden örnekleme + VAD + ASR boru hattını WAV dosyaları üzerinde çalıştırır.

## Durum (v0.1 — İlk Çalışan MVP Dilimi)

- **Çalışan ve test edilenler:**
  - `sozyansi-core` (48 kHz stereo → 16 kHz mono yeniden örnekleme, enerji tabanlı VAD dilimleme, ~10 sn üst sınır, segment birleştirme, Markdown/SRT/VTT dışa aktarma, WAV okuma/kodlama).
  - `sozyansi-asr` (`whisper-server` HTTP multipart istemcisi yerel TCP mock sunucusuyla doğrulandı, `MockTranscriber` ve `Translator` arayüzü).
  - `sozyansi dosya` uçtan uca CLI ve TUI/düz stdout akışı (sahte arka uçla tam boru hattı testi).
- **Henüz donanım/paket üzerinde çalıştırılmayanlar:**
  - `sozyansi-capture` PipeWire kodu `micforge` desenleriyle yazılmıştır ancak bu geliştirme ortamında `libpipewire-0.3-dev` / PipeWire sunucusu bulunmadığından canlı PipeWire yakalama gerçek Arch/CachyOS oturumunda henüz çalıştırılmamıştır (GitHub Actions Linux CI'da `libpipewire-0.3-dev` ile derleme ve test doğrulanır).
  - Gömülü `whisper-rs` (Vulkan) özelliği `whisper.cpp` CMake/Clang derleme zinciri gerektirdiğinden varsayılan kapalıdır.
  - Wayland `wlr-layer-shell` click-through katmanı ve EN→TR çeviri arka ucu yol haritasındadır (`docs/YOL_HARITASI.md`).

## Kurulum

### Gereksinimler

- Rust 1.89+ (`edition = 2024`)
- Linux canlı yakalama için: PipeWire ve geliştirme başlıkları (`libpipewire-0.3-dev`, `clang`, `pkg-config` veya Arch/CachyOS'ta `pipewire`, `clang`, `pkgconf`)
- Çıkarım için: Vulkan destekli `whisper-server` (önerilen) veya gömülü `whisper-rs`

### Model İndirme

Model dosyaları depoda tutulmaz. İlk kullanımdan önce bir GGML Whisper modeli indirin:

```bash
mkdir -p ~/.local/share/sozyansi/models
curl -L -o ~/.local/share/sozyansi/models/ggml-base.bin \
  https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin
```

Türkçe veya çok dilli yüksek doğruluk için `ggml-small.bin` ya da `ggml-medium.bin` seçebilirsiniz.

### `whisper-server` (Intel Arc A750 / Vulkan — Önerilen)

`whisper.cpp` deposunu Vulkan desteğiyle derleyip yerel sunucuyu başlatın:

```bash
cmake -B build -DGGML_VULKAN=1
cmake --build build -j --target whisper-server
./build/bin/whisper-server -m ~/.local/share/sozyansi/models/ggml-base.bin --host 127.0.0.1 --port 8178
```

### SözYansı Derleme

```bash
# Varsayılan (Linux PipeWire + whisper-server HTTP arka ucu)
cargo build --release

# Gömülü whisper-rs + Vulkan ile derlemek isterseniz (cmake, clang, shaderc gerektirir):
cargo build --release --features vulkan
```

## Kullanım

```bash
# Etkin PipeWire ses çıkışlarını ve uygulamaları listele (Linux)
sozyansi cihazlar

# Varsayılan sistem çıkışından canlı altyazı + oturum sonu Markdown notu
sozyansi dinle --dil en --cikti notlar.md

# Yalnızca belirli bir uygulamayı (ör. Firefox) yakala, düz stdout ve SRT çıktısı
sozyansi dinle --uygulama firefox --dil en --duz --cikti altyazi.srt

# Bir WAV dosyasını whisper-server ile yazıya dök
sozyansi dosya kayit.wav --dil tr --cikti transkript.vtt

# Model veya sunucu olmadan boru hattını hızlıca dene (sahte ASR)
sozyansi dosya kayit.wav --sahte --duz --cikti ornek.srt
```

### Örnek Çıktı *(örnek)*

```text
[00:00] Merhaba, bu yerel bir ses testidir.
[00:04] Konuşma dilimleri sessizlikte kesilerek yazıya dökülür.
```

## Mimari

- `crates/sozyansi-core`: `Resampler` (pencereli sinc, 48k stereo → 16k mono), `VadEngine` / `EnergyVad` / `SpeechSlicer` (azami ~10 sn dilimleme), `AudioPipeline` (sınırlı kanal + işçi thread), `TranscriptSegment` birleştirme, `Markdown` / `SRT` / `VTT` dışa aktarma, WAV G/Ç.
- `crates/sozyansi-capture`: Linux PipeWire monitör ve `Stream/Output/Audio` yakalama (`rtrb` kilitsiz halka tampon).
- `crates/sozyansi-asr`: `Transcriber` ve `Translator` trait'leri, `WhisperServerTranscriber`, `WhisperRsTranscriber` (opsiyonel `whisper-rs`/`vulkan`), `MockTranscriber`.
- `crates/sozyansi`: `clap` CLI (`dinle`, `dosya`, `cihazlar`) ve `ratatui` canlı terminal arayüzü.

## Yol Haritası

Ayrıntılar için [`docs/YOL_HARITASI.md`](YOL_HARITASI.md) dosyasına bakın:
- Hyprland / Wayland için `wlr-layer-shell` click-through canlı altyazı katmanı
- `arclm` / yerel LLM veya NLLB ile EN → TR çeviri arka ucu
- Silero VAD ONNX entegrasyonu

## Lisans

Bu proje `MIT` veya `Apache-2.0` çift lisansı altındadır (`LICENSE-MIT` ve `LICENSE-APACHE`).
