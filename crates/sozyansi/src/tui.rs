//! Canlı altyazı akışı için `ratatui` terminal arayüzü ve düz stdout yazıcı.

use std::io::{self, IsTerminal, Stdout, Write};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Wrap};
use sozyansi_core::export::format_clock_time;
use sozyansi_core::segment::TranscriptSegment;

/// TUI ekranında gösterilen oturum durumu.
#[derive(Debug, Clone)]
pub struct DisplayState {
    pub source_label: String,
    pub backend_label: String,
    pub language_label: String,
    pub status_text: String,
    pub segments: Vec<TranscriptSegment>,
    pub warnings: Vec<String>,
    pub scroll_offset: usize,
    pub auto_scroll: bool,
}

impl DisplayState {
    pub fn new(source_label: String, backend_label: String, language_label: String) -> Self {
        Self {
            source_label,
            backend_label,
            language_label,
            status_text: "Başlatılıyor...".into(),
            segments: Vec::new(),
            warnings: Vec::new(),
            scroll_offset: 0,
            auto_scroll: true,
        }
    }
}

/// Terminal UI veya düz stdout çıktı soyutlaması.
pub enum SubtitleUi {
    Tui(TuiGuard),
    Plain,
}

impl SubtitleUi {
    /// `--duz` seçilmediyse ve stdout bir TTY ise TUI başlatır, aksi halde düz moda geçer.
    pub fn start(plain_requested: bool) -> io::Result<Self> {
        if !plain_requested && io::stdout().is_terminal() {
            Ok(Self::Tui(TuiGuard::enter()?))
        } else {
            Ok(Self::Plain)
        }
    }

    /// Yeni bir transkript segmenti geldiğinde ekrana yansıtır.
    pub fn on_segment(&mut self, state: &mut DisplayState, seg: TranscriptSegment) {
        if matches!(self, Self::Plain) {
            let ts = format_clock_time(seg.start_ms);
            println!("[{ts}] {}", seg.text.trim());
            if let Some(tr) = seg.translated.as_deref().filter(|s| !s.trim().is_empty()) {
                println!("       -> {}", tr.trim());
            }
            let _ = io::stdout().flush();
        }
        state.segments.push(seg);
        if state.auto_scroll {
            state.scroll_offset = state.segments.len().saturating_sub(1);
        }
    }

    /// Uyarı/bilgi satırını işler.
    pub fn on_warning(&mut self, state: &mut DisplayState, msg: String) {
        if matches!(self, Self::Plain) {
            eprintln!("[uyarı] {msg}");
        }
        state.warnings.push(msg);
    }

    /// TUI etkinse bir kare çizer ve kullanıcı tuşlarını yoklar (`true` -> çıkış istendi).
    pub fn tick_and_draw(&mut self, state: &mut DisplayState) -> io::Result<bool> {
        let Self::Tui(guard) = self else {
            return Ok(false);
        };
        guard.draw(state)?;

        while event::poll(Duration::from_millis(0))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(true),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(true);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.auto_scroll = false;
                        state.scroll_offset = state.scroll_offset.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if state.scroll_offset + 1 < state.segments.len() {
                            state.scroll_offset += 1;
                        }
                        if state.scroll_offset + 1 >= state.segments.len() {
                            state.auto_scroll = true;
                        }
                    }
                    KeyCode::End | KeyCode::Char('G') => {
                        state.auto_scroll = true;
                        state.scroll_offset = state.segments.len().saturating_sub(1);
                    }
                    _ => {}
                }
            }
        }
        Ok(false)
    }
}

/// Terminal raw/alternate screen modunu drop sırasında güvenle geri yükler.
pub struct TuiGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TuiGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
    }

    fn draw(&mut self, state: &DisplayState) -> io::Result<()> {
        self.terminal.draw(|frame| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(6),
                    Constraint::Length(5),
                ])
                .split(frame.area());

            let header = Paragraph::new(Line::from(vec![
                Span::styled(
                    " SözYansı ",
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!(
                    "  Kaynak: {}  |  Motor: {}  |  Dil: {}  |  Durum: {}",
                    state.source_label,
                    state.backend_label,
                    state.language_label,
                    state.status_text
                )),
            ]))
            .block(Block::default().borders(Borders::ALL).title("Oturum"));
            frame.render_widget(header, chunks[0]);

            let visible_height = chunks[1].height.saturating_sub(2) as usize;
            let total = state.segments.len();
            let start = if state.auto_scroll {
                total.saturating_sub(visible_height)
            } else {
                state
                    .scroll_offset
                    .min(total.saturating_sub(visible_height.max(1)))
            };

            let items: Vec<ListItem> = state.segments[start..]
                .iter()
                .map(|seg| {
                    let ts = format_clock_time(seg.start_ms);
                    let mut lines = vec![Line::from(vec![
                        Span::styled(format!("[{ts}] "), Style::default().fg(Color::DarkGray)),
                        Span::raw(seg.text.trim()),
                    ])];
                    if let Some(tr) = seg.translated.as_deref() {
                        lines.push(Line::from(vec![
                            Span::raw("        "),
                            Span::styled(tr.trim(), Style::default().fg(Color::Cyan)),
                        ]));
                    }
                    ListItem::new(lines)
                })
                .collect();

            let feed = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!("Canlı Akış ({} segment)", state.segments.len())),
            );
            frame.render_widget(feed, chunks[1]);

            let latest_text = state
                .segments
                .last()
                .map(|s| s.text.trim().to_string())
                .or_else(|| state.warnings.last().cloned())
                .unwrap_or_else(|| "Konuşma bekleniyor...".into());

            let footer = Paragraph::new(latest_text)
                .style(
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )
                .wrap(Wrap { trim: true })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title("Son Altyazı  |  q/Esc: Durdur ve kaydet  |  ↑/↓: Kaydır"),
                );
            frame.render_widget(footer, chunks[2]);
        })?;
        Ok(())
    }
}

impl Drop for TuiGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}
