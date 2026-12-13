# SözYansı Durum Raporu

- **Depo URL'si:** `https://github.com/Shidori5417/sozyansi` (`PRIVATE`)
- **İlk MVP Commit SHA:** `f93d726546c410d7908ade82290dbb8002a217ed` (bu durum raporunun eklendiği commit ile güncellenmiştir)

## Ne Çalışıyor? (Doğrulanan Komutlar)

1. **`sozyansi-core` ses işleme ve dışa aktarma (16 birim testi geçti):**
   - Akışlı pencereli sinc yeniden örnekleyici (`Resampler`: 48 kHz stereo ve 44.1 kHz stereo → 16 kHz mono, Nyquist üstü örtüşme bastırma, akışlı/tek-seferlik tutarlılığı).
   - Enerji tabanlı VAD (`EnergyVad`), isteğe bağlı Silero adaptör arayüzü (`SileroPredictor` / `SileroVad`) ve konuşma dilimleyici (`SpeechSlicer`: ön tampon, sessizlikte kesme, ~10 sn azami dilim üst sınırı, kısa tıklama eleme).
   - Zaman damgalı segment birleştirme (`merge_segments`, sınır kelime örtüşme temizliği) ve `Markdown` / `SRT` / `WebVTT` dışa aktarma.
   - 16-bit PCM / float WAV okuma ve bellek içi 16 kHz mono WAV kodlama.
2. **`sozyansi-asr` (1 birim testi geçti):**
   - `Transcriber` ve `Translator` trait sözleşmeleri, `MockTranscriber`, `WhisperServerTranscriber` (`POST /inference` multipart WAV + `verbose_json` ayrıştırma — yerel `TcpListener` mock sunucu testiyle doğrulandı) ve `#[cfg(feature = "whisper-rs")]` / `vulkan` destekli `WhisperRsTranscriber`.
3. **`sozyansi` CLI ve `dosya` uçtan uca akışı (2 entegrasyon testi geçti):**
   - `sozyansi dosya <wav> --sahte --duz --cikti <yol>` gerçek CLI ikilisi üzerinden 48 kHz stereo WAV → 16 kHz mono yeniden örnekleme → VAD → sınırlı kanal → `MockTranscriber` → `stdout` ve `.srt`/`.vtt`/`.md` çıktılarını üretti.
   - `sozyansi-capture` Windows/non-PipeWire hedefinde `UnsupportedPlatform` döndürdüğü ve `AudioNodeInfo::matches_query` sorgu eşleşmesi (2 birim testi) doğrulandı.

### Doğrulama Komutları

- **Windows (`x86_64-pc-windows-gnu`):**
  - `cargo fmt --all --check` → geçti
  - `cargo clippy --workspace --all-targets --offline -- -D warnings` → geçti (0 uyarı)
  - `cargo test --workspace --offline` → **21 / 21 geçti** (`16` core + `2` capture + `1` asr + `2` CLI entegrasyon)
- **WSL Ubuntu (`x86_64-unknown-linux-gnu`):**
  - `cargo test -p sozyansi-core -p sozyansi-asr -p sozyansi --no-default-features` → **19 / 19 geçti** (`16` core + `1` asr + `2` CLI entegrasyon)
  - `cargo check -p sozyansi-capture` → WSL'de `libpipewire-0.3-dev` ve `pkg-config` kurulu olmadığı ve `sudo -n` etkileşimli parola istediği için `libspa-sys v0.10.1` aşamasında `pkg-config --libs --cflags libpipewire-0.3` bulunamayarak durdu (beklenen durum).

## Testler ve CI Durumu

- `.github/workflows/ci.yml` (`ubuntu-24.04` üzerinde `libpipewire-0.3-dev libclang-dev clang pkg-config` kurulumuyla `fmt + clippy + test`, ayrıca `windows-latest` üzerinde `clippy + test`) eklendi ve push ile GitHub Actions üzerinde tetiklendi.

## Ne Eksik?

- `sozyansi-capture` PipeWire modülü gerçek PipeWire geliştirme başlıkları (`libpipewire-0.3-dev`) ve çalışan bir PipeWire ses sunucusu üzerinde canlı sesle henüz test edilmedi.
- `sozyansi-asr` `whisper-rs` (`vulkan`) özelliği bu ortamda CMake/Clang/Vulkan SDK bulunmadığından derlenmedi (varsayılan `whisper-server` HTTP arka ucu saf Rust ile çalışır).
- Stretch hedefler olan Wayland `wlr-layer-shell` click-through altyazı katmanı ve EN→TR çeviri uygulaması `docs/YOL_HARITASI.md` içinde tasarım olarak bırakıldı.

## Bir Sonraki 3 Adım

1. Arch / CachyOS + Hyprland makinesinde `pipewire`, `clang`, `pkgconf` ile `cargo test --workspace` ve gerçek `sozyansi dinle --uygulama firefox` akışını doğrulamak.
2. Intel Arc A750 üzerinde `-DGGML_VULKAN=1` ile derlenen `whisper-server` (`ggml-base.bin` / `ggml-small.bin`) ile uçtan uca canlı altyazı gecikmesini test etmek.
3. `sozyansi-overlay` (`smithay-client-toolkit` + `zwlr_layer_shell_v1` boş giriş bölgesi) ve `arclm` / yerel LLM destekli `Translator` arka ucunu eklemek.

## Güncelleme (CI)

- İlk push'ta Linux CI işi `sozyansi-capture` derlemesinde başarısız oldu (`parse_audio_node` çağrısında `&ObjectType` beklenirken değer geçiriliyordu; ardından clippy `chunks_exact_to_as_chunks`). İkisi de düzeltildi.
- `dd4c731` itibarıyla GitHub Actions'ta **Linux (PipeWire dahil)** ve **Windows** işleri yeşil. PipeWire yakalama kodu artık CI'da `libpipewire-0.3-dev` ile derleniyor ve clippy'den geçiyor; canlı sesle çalıştırma hâlâ gerçek bir PipeWire oturumunda denenmeli.
