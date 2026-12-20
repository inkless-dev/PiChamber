//! PiChamber Native desktop app.
//!
//! Flags (development and parity captures):
//! - `--theme <id>`: a built-in theme id (default `pichamber-dark`).
//! - `--size <W>x<H>`: initial window size in logical px (default 1280x800).
//! - `--server <url>`: connect to a running PiChamber server (e.g. `http://127.0.0.1:3902`,
//!   or `tools/replay-server`). Without it the bundled local server is used.
//! - `--session <id>`: open this session once connected.
//! - `--expand`: open every turn's activity rail.
//! - `--scroll <px>`: initial transcript scroll offset.
//! - `--detail <file>`: show a session from a saved detail response (or a recorded fixture's
//!   `*.rest.json`, whose `detail` key is used).
//! - `--frame-log <path>`: append one JSONL timing line per rendered frame (`tools/bench`).

// Release builds on Windows are GUI programs: no console window opens beside the app (logs go
// to the log file; writes to the missing stdout/stderr are dropped by std).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod add_server;
mod ansi_text;
mod arrivals;
mod attachments_ui;
mod autocomplete;
mod background_tasks;
mod chrome;
mod command_score;
mod composer;
mod composer_data;
mod composer_toggles;
mod context_panel;
mod context_usage;
mod dialog_dock;
mod draft;
mod draft_branch;
mod draft_runtime;
mod draft_starters;
mod draft_switches;
mod draft_view;
mod draft_wiring;
mod file_editor;
mod file_icons;
mod files_ops;
mod files_panel;
mod folder_cycle;
mod frame_log;
mod git_branch_menu;
mod git_changes;
mod git_diff;
mod git_graph_view;
mod git_history;
mod git_panel;
mod git_stashes;
mod header;
mod icons;
mod input_mode;
mod live;
mod live_status;
mod loading_logo;
mod local_server;
mod md_images;
mod md_view;
mod message_files;
mod message_queue;
mod model;
mod model_controls;
mod model_lists;
mod notice_row;
mod persist;
mod queue_chips;
mod queue_wiring;
mod rail;
mod reveal;
mod sandbox_text;
mod selection;
mod server_menu;
mod session_menu;
mod shell;
mod shortcuts;
mod sidebar;
mod sidebar_frame;
mod sign_in;
mod starter_chips;
mod starters_io;
mod text_select;
mod theme_prefs;
mod timeline;
mod toast;
mod transcript_keys;
mod wallpaper;
mod wallpaper_prefs;
mod wallpaper_view;
mod working_status;
mod worktree_tasks;

use gpui_kit::*;
use pc_theme::Variant;
use pc_ui::tokens::chrome::MIN_WINDOW;
use pc_ui::{Assets, Ui, fonts::Fonts};

struct Args {
    theme: Option<String>,
    size: (f32, f32),
    detail: Option<String>,
    scroll: Option<f32>,
    server: Option<String>,
    session: Option<String>,
    expand: bool,
    /// `--toasts`: queue the parity capture's three toasts (success, warning, error).
    toasts: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        theme: None,
        size: (1280.0, 800.0),
        detail: None,
        scroll: None,
        server: None,
        session: None,
        expand: false,
        toasts: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            // Answered before any window or GPU work, so packages can be smoke-tested headless.
            "--version" => {
                println!("pichamber-native {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" => {
                println!(
                    "usage: pichamber-native [--server URL] [--session ID] [--theme NAME] [--size WxH] [--version]\n\
                     Without --server it starts the bundled local server."
                );
                std::process::exit(0);
            }
            "--theme" => args.theme = it.next(),
            "--detail" => args.detail = it.next(),
            "--server" => args.server = it.next(),
            "--session" => args.session = it.next(),
            "--expand" => args.expand = true,
            "--toasts" => args.toasts = true,
            "--frame-log" => {
                if let Some(p) = it.next()
                    && let Err(e) = frame_log::init(&p)
                {
                    log::error!("--frame-log {p}: {e}");
                }
            }
            "--scroll" => args.scroll = it.next().and_then(|s| s.parse().ok()),
            "--size" => {
                if let Some((w, h)) = it.next().as_deref().and_then(|s| s.split_once('x'))
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                {
                    args.size = (w, h);
                }
            }
            _ => {}
        }
    }
    args
}

fn load_detail(path: &str) -> anyhow::Result<pc_sync::Transcript> {
    let mut value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    if let Some(detail) = value.get_mut("detail") {
        value = detail.take();
    }
    let detail: pc_protocol::rest::SessionDetailResponse = serde_json::from_value(value)?;
    Ok(pc_sync::hydrate::transcript_from_detail(
        &detail,
        model::now_ms(),
    ))
}

/// Logs go to stderr, and in Windows release builds (no console) to `native.log` in the data
/// directory, replaced on each start. `RUST_LOG` filters as usual (default: warnings and up).
fn init_logging() {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"));
    if cfg!(all(windows, not(debug_assertions)))
        && let Ok(dir) = local_server::data_dir()
        && std::fs::create_dir_all(&dir).is_ok()
        && let Ok(file) = std::fs::File::create(dir.join("native.log"))
    {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    builder.init();
}

fn main() {
    init_logging();
    let args = parse_args();
    let transcript = args.detail.as_deref().and_then(|p| {
        load_detail(p)
            .inspect_err(|e| log::error!("--detail {p}: {e:#}"))
            .ok()
    });
    let theme = args
        .theme
        .as_deref()
        .and_then(pc_theme::preset)
        .unwrap_or_else(|| pc_theme::default_theme(Variant::Dark));
    application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);

        let fonts = Fonts::resolve(&cx.text_system().all_font_names());
        log::info!("fonts: {fonts:?}, theme: {}", theme.metadata.id);
        cx.set_global(Ui::new(theme, fonts));
        composer::sync_editor_theme(cx);

        let bounds = Bounds::centered(None, size(px(args.size.0), px(args.size.1)), cx);
        // Not `gpui_kit::open_window`: its Root draws a rounded, shadowed Linux frame with a 20 px
        // margin. Electron's frameless window has none; `chrome::frame` draws ours.
        let scroll = args.scroll;
        let expand = args.expand;
        let toasts = args.toasts;
        let (server, session) = (args.server.clone(), args.session.clone());
        let has_detail = args.detail.is_some();
        let theme_locked = args.theme.is_some();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("PiChamber".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_decorations: Some(WindowDecorations::Client),
                window_min_size: Some(size(px(MIN_WINDOW.0), px(MIN_WINDOW.1))),
                app_id: Some("pichamber".into()),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    // Sample data only for an offline `--detail` view (bench, parity shots); a
                    // real connection starts empty and fills in from the server.
                    let initial = if has_detail {
                        model::ShellModel::demo()
                    } else {
                        model::ShellModel::default()
                    };
                    let mut shell = shell::Shell::new(initial, transcript, window, cx);
                    // `--theme` wins over the settings' theme.
                    shell.theme_locked = theme_locked;
                    if let Some(base) = server.as_deref() {
                        shell.servers.current = pc_client::hosts::ENV_HOST_ID.to_owned();
                        shell.servers.cli = Some(base.to_owned());
                        shell.connect(base, None);
                        if let Some(id) = session.clone() {
                            shell.select_session(id, cx);
                        }
                    } else if !has_detail {
                        // Local mode, the default.
                        match local_server::config() {
                            Ok(config) => {
                                shell.start_local(config, session.clone(), cx);
                                // The saved default server, when it answers.
                                shell.boot_default_server(cx);
                            }
                            Err(e) => log::error!("local server: {e:#}"),
                        }
                    }
                    if expand {
                        shell.expand_all();
                    }
                    if toasts {
                        shell.toast_demo(cx);
                    }
                    if let Some(y) = scroll {
                        shell.scroll_to(y);
                    }
                    shell
                })
            },
        )
        .detach_and_log_err(cx);
    });
}
