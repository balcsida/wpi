//! The few rules of style that libadwaita does not have.
//!
//! Colours are the named colours of libadwaita, so that light, dark and
//! high contrast follow the system.

use gtk::gdk;

/// The style sheet of the program.
const CSS: &str = "
.wpi-strong { font-weight: bold; }

button.wpi-link {
    color: @accent_color;
    min-height: 0;
    min-width: 0;
    padding: 2px 4px;
}

.wpi-callout {
    border-radius: 12px;
    padding: 10px 14px;
}
.wpi-callout-good { background-color: alpha(@success_bg_color, 0.18); }
.wpi-callout-bad { background-color: alpha(@error_bg_color, 0.18); }
.wpi-callout-warning { background-color: alpha(@warning_bg_color, 0.22); }

.wpi-badge {
    border-radius: 99px;
    padding: 1px 10px;
    font-weight: bold;
    font-size: 0.85em;
}
.wpi-badge-plain { background-color: alpha(currentColor, 0.12); }
.wpi-badge-muted { background-color: alpha(currentColor, 0.08); }
.wpi-badge-good { background-color: alpha(@success_bg_color, 0.3); }
.wpi-badge-bad { background-color: alpha(@error_bg_color, 0.3); }
.wpi-badge-warning { background-color: alpha(@warning_bg_color, 0.35); }

.wpi-step {
    border-radius: 99px;
    padding: 3px 12px;
}
.wpi-step-current {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
    font-weight: bold;
}
.wpi-step-done { color: @success_color; }
.wpi-step-todo { opacity: 0.65; }

row.wpi-tone-good .subtitle { color: @success_color; }
row.wpi-tone-bad .subtitle { color: @error_color; }
row.wpi-tone-warning .subtitle { color: @warning_color; }
row.wpi-tone-muted .subtitle { opacity: 0.65; }
row.wpi-mono .subtitle, row.wpi-mono-title .title { font-family: monospace; }

.wpi-band {
    padding: 12px 14px;
    margin: 12px 12px 0 12px;
}

.wpi-listrow {
    padding: 12px;
}
.wpi-listrow list.boxed-list {
    box-shadow: none;
    background: none;
    border-radius: 0;
}

.wpi-code {
    font-family: monospace;
    padding: 8px 10px;
    border-radius: 6px;
    background: alpha(currentColor, 0.08);
}

.wpi-log { font-size: 0.92em; }
";

/// Loads the style sheet for the display, once.
pub fn install() {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if DONE.with(|done| done.replace(true)) {
        return;
    }
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}
