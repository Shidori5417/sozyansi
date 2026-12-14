//! Linux PipeWire ses yakalama arka ucu.
//!
//! `micforge` referansındaki gerçek zamanlı ses thread'i kurallarına uyar:
//! `CaptureRt::process` içinde bellek ayırma, serbest bırakma, kilit alma veya
//! engelleyici G/Ç yapılmaz; veriler `rtrb` kilitsiz halka tamponuyla aktarılır.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamRc};
use rtrb::{Producer, RingBuffer};
use spa::pod::Pod;

use crate::{
    AudioNodeInfo, CaptureConfig, CaptureError, CaptureEvent, CaptureSession, CaptureStats,
    CaptureTarget, SampleConsumer,
};

enum Command {
    Quit,
}

pub(crate) struct PipeWireSession {
    cmd: pw::channel::Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl PipeWireSession {
    pub(crate) fn shutdown(&mut self) {
        let _ = self.cmd.send(Command::Quit);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PipeWireSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) fn start_session(
    cfg: CaptureConfig,
) -> Result<(CaptureSession, SampleConsumer, mpsc::Receiver<CaptureEvent>), CaptureError> {
    let (cmd_tx, cmd_rx) = pw::channel::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);

    let ring_cap = cfg
        .ring_capacity_samples
        .max(cfg.sample_rate as usize * cfg.channels as usize);
    let (producer, consumer) = RingBuffer::<f32>::new(ring_cap);
    let stats = Arc::new(CaptureStats::default());
    let stats_thread = stats.clone();
    let cfg_channels = cfg.channels.max(1) as usize;

    let thread = thread::Builder::new()
        .name("sozyansi-pw".into())
        .spawn(move || {
            if let Err(e) = run_loop(cfg, cmd_rx, event_tx, producer, stats_thread, &ready_tx) {
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| CaptureError::Backend(e.to_string()))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok((
            CaptureSession {
                inner: PipeWireSession {
                    cmd: cmd_tx,
                    thread: Some(thread),
                },
                stats,
            },
            SampleConsumer {
                rx: consumer,
                channels: cfg_channels,
            },
            event_rx,
        )),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(CaptureError::Backend(e))
        }
        Err(_) => Err(CaptureError::Backend(
            "PipeWire thread'i beklenmedik şekilde sonlandı".into(),
        )),
    }
}

pub(crate) fn list_nodes(timeout: Duration) -> Result<Vec<AudioNodeInfo>, CaptureError> {
    let (tx, rx) = mpsc::sync_channel(1);
    let handle = thread::Builder::new()
        .name("sozyansi-pw-list".into())
        .spawn(move || {
            let res = collect_nodes_once(timeout);
            let _ = tx.send(res);
        })
        .map_err(|e| CaptureError::Backend(e.to_string()))?;

    let result = rx
        .recv()
        .map_err(|_| CaptureError::Backend("PipeWire listeleme thread'i yanıt vermedi".into()))?;
    let _ = handle.join();
    result.map_err(CaptureError::Backend)
}

fn collect_nodes_once(timeout: Duration) -> Result<Vec<AudioNodeInfo>, String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)
        .map_err(|e| format!("PipeWire ana döngüsü oluşturulamadı: {e}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|e| format!("PipeWire bağlamı oluşturulamadı: {e}"))?;
    let core = context
        .connect_rc(None)
        .map_err(|e| format!("PipeWire sunucusuna bağlanılamadı: {e}"))?;
    let registry = core
        .get_registry_rc()
        .map_err(|e| format!("PipeWire kayıt defteri alınamadı: {e}"))?;

    let nodes: Rc<RefCell<BTreeMap<u32, AudioNodeInfo>>> = Rc::new(RefCell::new(BTreeMap::new()));
    let nodes_add = nodes.clone();
    let nodes_rm = nodes.clone();

    let _reg = registry
        .add_listener_local()
        .global(move |g| {
            if let Some(info) = parse_audio_node(g.id, &g.type_, g.props) {
                nodes_add.borrow_mut().insert(g.id, info);
            }
        })
        .global_remove(move |id| {
            nodes_rm.borrow_mut().remove(&id);
        })
        .register();

    let ml_quit = mainloop.downgrade();
    let timer = mainloop.loop_().add_timer(move |_| {
        if let Some(ml) = ml_quit.upgrade() {
            ml.quit();
        }
    });
    let _ = timer.update_timer(Some(timeout), None);

    mainloop.run();

    let mut list: Vec<AudioNodeInfo> = nodes.borrow().values().cloned().collect();
    list.sort_by(|a, b| a.media_class.cmp(&b.media_class).then(a.name.cmp(&b.name)));
    Ok(list)
}

struct LoopState {
    target: CaptureTarget,
    sample_rate: u32,
    channels: u16,
    nodes: BTreeMap<u32, AudioNodeInfo>,
    connected_target: Option<String>,
    capture: StreamRc,
    events: mpsc::Sender<CaptureEvent>,
    stats: Arc<CaptureStats>,
}

impl LoopState {
    fn emit_nodes(&self) {
        let mut list: Vec<AudioNodeInfo> = self.nodes.values().cloned().collect();
        list.sort_by(|a, b| a.media_class.cmp(&b.media_class).then(a.name.cmp(&b.name)));
        let _ = self.events.send(CaptureEvent::Nodes(list));
    }

    fn sync_target(&mut self) {
        match &self.target {
            CaptureTarget::DefaultMonitor => {
                if self.connected_target.is_none() {
                    match connect_stream(&self.capture, None, true, self.sample_rate, self.channels)
                    {
                        Ok(()) => {
                            self.connected_target = Some("default-monitor".into());
                            let _ = self
                                .events
                                .send(CaptureEvent::Connected("Varsayılan çıkış monitörü".into()));
                        }
                        Err(e) => {
                            let _ = self.events.send(CaptureEvent::Error(format!(
                                "Varsayılan çıkış monitörüne bağlanılamadı: {e}"
                            )));
                        }
                    }
                }
            }
            CaptureTarget::Application(query) => {
                let matched = self
                    .nodes
                    .values()
                    .find(|n| n.media_class == "Stream/Output/Audio" && n.matches_query(query))
                    .or_else(|| self.nodes.values().find(|n| n.matches_query(query)))
                    .cloned();

                let desired_key = matched
                    .as_ref()
                    .map(|n| n.serial.clone().unwrap_or_else(|| n.name.clone()));

                if desired_key != self.connected_target {
                    if self.connected_target.take().is_some() {
                        let _ = self.capture.disconnect();
                        self.stats.capturing.store(false, Relaxed);
                    }
                    if let (Some(node), Some(target_ref)) = (&matched, &desired_key) {
                        let capture_sink = node.media_class == "Audio/Sink";
                        match connect_stream(
                            &self.capture,
                            Some(target_ref),
                            capture_sink,
                            self.sample_rate,
                            self.channels,
                        ) {
                            Ok(()) => {
                                self.connected_target = Some(target_ref.clone());
                                let label = format!("{} ({})", node.description, node.name);
                                let _ = self.events.send(CaptureEvent::Connected(label));
                            }
                            Err(e) => {
                                let _ = self.events.send(CaptureEvent::Error(format!(
                                    "Uygulama akışına bağlanılamadı: {e}"
                                )));
                            }
                        }
                    } else {
                        let _ = self.events.send(CaptureEvent::Waiting(query.clone()));
                    }
                }
            }
        }
    }
}

fn run_loop(
    cfg: CaptureConfig,
    cmd_rx: pw::channel::Receiver<Command>,
    events: mpsc::Sender<CaptureEvent>,
    producer: Producer<f32>,
    stats: Arc<CaptureStats>,
    ready: &mpsc::SyncSender<Result<(), String>>,
) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)
        .map_err(|e| format!("PipeWire ana döngüsü oluşturulamadı: {e}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|e| format!("PipeWire bağlamı oluşturulamadı: {e}"))?;
    let core = context.connect_rc(None).map_err(|_| {
        "PipeWire sunucusuna bağlanılamadı. PipeWire çalışıyor mu?\n\
         Kontrol: systemctl --user status pipewire pipewire-pulse wireplumber"
            .to_string()
    })?;
    let registry = core
        .get_registry_rc()
        .map_err(|e| format!("PipeWire kayıt defteri alınamadı: {e}"))?;

    let capture = StreamRc::new(
        core.clone(),
        "sozyansi-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Accessibility",
            *pw::keys::NODE_NAME => "sozyansi_capture",
            *pw::keys::NODE_DESCRIPTION => "SözYansı Yakalama",
            "node.dont-fallback" => "true",
        },
    )
    .map_err(|e| format!("Yakalama akışı oluşturulamadı: {e}"))?;

    let st_err = events.clone();
    let stats_rt = stats.clone();
    let _stream_listener = capture
        .add_local_listener_with_user_data(CaptureRt {
            producer,
            stats: stats_rt,
            channels: cfg.channels.max(1) as usize,
        })
        .state_changed(move |_, _, _, new| {
            if let pw::stream::StreamState::Error(msg) = new {
                let _ = st_err.send(CaptureEvent::Error(format!("PipeWire akış hatası: {msg}")));
            }
        })
        .process(|stream, rt| rt.process(stream))
        .register()
        .map_err(|e| e.to_string())?;

    let state = Rc::new(RefCell::new(LoopState {
        target: cfg.target,
        sample_rate: cfg.sample_rate,
        channels: cfg.channels.max(1),
        nodes: BTreeMap::new(),
        connected_target: None,
        capture,
        events: events.clone(),
        stats,
    }));

    let st_add = state.clone();
    let st_rm = state.clone();
    let _reg_listener = registry
        .add_listener_local()
        .global(move |g| {
            if let Some(info) = parse_audio_node(g.id, &g.type_, g.props) {
                let mut s = st_add.borrow_mut();
                s.nodes.insert(g.id, info);
                s.emit_nodes();
                s.sync_target();
            }
        })
        .global_remove(move |id| {
            let mut s = st_rm.borrow_mut();
            if s.nodes.remove(&id).is_some() {
                s.emit_nodes();
                s.sync_target();
            }
        })
        .register();

    let ml_core = mainloop.downgrade();
    let ev_core = events.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _seq, res, msg| {
            if id == pw::core::PW_ID_CORE && res == -32 {
                let _ = ev_core.send(CaptureEvent::Fatal(format!(
                    "PipeWire bağlantısı koptu: {msg}"
                )));
                if let Some(ml) = ml_core.upgrade() {
                    ml.quit();
                }
            }
        })
        .register();

    let ml_cmd = mainloop.downgrade();
    let _cmd = cmd_rx.attach(mainloop.loop_(), move |cmd| match cmd {
        Command::Quit => {
            if let Some(ml) = ml_cmd.upgrade() {
                ml.quit();
            }
        }
    });

    let _ = ready.send(Ok(()));
    state.borrow_mut().sync_target();
    mainloop.run();

    let _ = state.borrow().capture.disconnect();
    Ok(())
}

fn parse_audio_node(
    id: u32,
    type_: &pw::types::ObjectType,
    props: Option<&pw::spa::utils::dict::DictRef>,
) -> Option<AudioNodeInfo> {
    if *type_ != pw::types::ObjectType::Node {
        return None;
    }
    let props = props?;
    let media_class = props.get(*pw::keys::MEDIA_CLASS).unwrap_or("");
    if media_class != "Audio/Sink" && media_class != "Stream/Output/Audio" {
        return None;
    }
    let name = props.get(*pw::keys::NODE_NAME).unwrap_or("");
    if name.is_empty() || name.starts_with("sozyansi") {
        return None;
    }
    let description = props
        .get(*pw::keys::NODE_DESCRIPTION)
        .or_else(|| props.get(*pw::keys::NODE_NICK))
        .unwrap_or(name)
        .to_string();

    Some(AudioNodeInfo {
        id,
        serial: props.get("object.serial").map(ToOwned::to_owned),
        name: name.to_string(),
        description,
        media_class: media_class.to_string(),
        app_name: props.get("application.name").map(ToOwned::to_owned),
        process_binary: props
            .get("application.process.binary")
            .map(ToOwned::to_owned),
    })
}

fn connect_stream(
    stream: &StreamRc,
    target: Option<&str>,
    capture_sink: bool,
    sample_rate: u32,
    channels: u16,
) -> Result<(), pw::Error> {
    let sink_flag = if capture_sink { "true" } else { "false" };
    let props = match target {
        Some(t) => properties! {
            *pw::keys::TARGET_OBJECT => t,
            "stream.capture.sink" => sink_flag,
        },
        None => properties! {
            "stream.capture.sink" => sink_flag,
        },
    };
    // SAFETY: Geçerli akış ve sözlük işaretçileri; PipeWire sözlüğü içsel olarak kopyalar.
    unsafe {
        pw::sys::pw_stream_update_properties(stream.as_raw_ptr(), props.dict().as_raw_ptr());
    }
    let fmt = audio_format_pod(sample_rate, channels as u32);
    stream.connect(
        spa::utils::Direction::Input,
        None,
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
        &mut [Pod::from_bytes(&fmt).expect("geçerli format pod'u")],
    )
}

fn audio_format_pod(sample_rate: u32, channels: u32) -> Vec<u8> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(sample_rate);
    info.set_channels(channels);
    let mut pos = [0; spa::param::audio::MAX_CHANNELS];
    if channels == 1 {
        pos[0] = pw::spa::sys::SPA_AUDIO_CHANNEL_MONO;
    } else {
        pos[0] = pw::spa::sys::SPA_AUDIO_CHANNEL_FL;
        pos[1] = pw::spa::sys::SPA_AUDIO_CHANNEL_FR;
    }
    info.set_position(pos);
    pw::spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(pw::spa::pod::Object {
            type_: pw::spa::sys::SPA_TYPE_OBJECT_Format,
            id: pw::spa::sys::SPA_PARAM_EnumFormat,
            properties: info.into(),
        }),
    )
    .expect("format serileştirme")
    .0
    .into_inner()
}

/// Gerçek zamanlı yakalama durumu: `process` içinde bellek ayırma/kilit yok.
struct CaptureRt {
    producer: Producer<f32>,
    stats: Arc<CaptureStats>,
    channels: usize,
}

impl CaptureRt {
    fn process(&mut self, stream: &pw::stream::Stream) {
        let Some(mut buffer) = stream.dequeue_buffer() else {
            return;
        };
        let datas = buffer.datas_mut();
        let Some(d) = datas.first_mut() else {
            return;
        };
        let offset = d.chunk().offset() as usize;
        let size = d.chunk().size() as usize;
        let Some(bytes) = d.data() else {
            return;
        };
        let end = (offset + size).min(bytes.len());
        let bytes = &bytes[offset.min(end)..end];

        let total_samples = bytes.len() / 4;
        if total_samples == 0 {
            return;
        }
        self.stats.capturing.store(true, Relaxed);
        let frames = total_samples / self.channels.max(1);
        self.stats.frames_captured.fetch_add(frames as u64, Relaxed);

        // Yalnızca tam kareler yazılır: yarım kare yazmak kanalları kalıcı olarak kaydırır.
        let (writable, dropped) =
            crate::plan_frame_write(total_samples, self.producer.slots(), self.channels);
        if dropped > 0 {
            self.stats
                .dropped_samples
                .fetch_add(dropped as u64, Relaxed);
        }
        if writable > 0
            && let Ok(mut chunk) = self.producer.write_chunk_uninit(writable)
        {
            let (a, b) = chunk.as_mut_slices();
            let mut written = 0usize;
            for (slot, raw) in a
                .iter_mut()
                .chain(b.iter_mut())
                .zip(bytes.as_chunks::<4>().0.iter().take(writable))
            {
                let sample = f32::from_le_bytes(*raw);
                slot.write(sample);
                written += 1;
            }
            // SAFETY: Tam olarak `written` adet öğe `slot.write` ile başlatıldı.
            unsafe { chunk.commit(written) };
        }
    }
}
