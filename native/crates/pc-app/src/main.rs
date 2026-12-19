//! PiChamber Native desktop app.
//!
//! Flags (development and parity captures):
//! - `--theme <id>`: a built-in theme id (default `pichamber-dark`).
//! - `--size <W>x<H>`: initial window size in logical px (default 1280x800).

mod chrome;
mod composer;
mod header;
mod model;
mod rail;
mod shell;
mod sidebar;

use gpui_kit::*;
use pc_theme::Variant;
use pc_ui::tokens::chrome::MIN_WINDOW;
use pc_ui::{Assets, Ui, fonts::Fonts};

struct Args {
    theme: Option<String>,
    size: (f32, f32),
}

fn parse_args() -> Args {
    let mut args = Args {
        theme: None,
        size: (1280.0, 800.0),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--theme" => args.theme = it.next(),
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

fn main() {
    env_logger::init();
    let args = parse_args();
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

        let bounds = Bounds::centered(None, size(px(args.size.0), px(args.size.1)), cx);
        // Not `gpui_kit::open_window`: its Root draws a rounded, shadowed Linux frame with a 20 px
        // margin. Electron's frameless window has none; `chrome::frame` draws ours.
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
            |_, cx| cx.new(|cx| shell::Shell::new(model::ShellModel::demo(), cx)),
        )
        .detach_and_log_err(cx);
    });
}
