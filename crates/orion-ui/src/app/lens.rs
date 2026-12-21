//! Lens switching and the chat's requests back to the shell.

use std::sync::Arc;

use gpui_kit::{App, Context};
use orion_core::Role;

use crate::chat::ChatEvent;

use super::pty::{pty_sink, spawn_pty_pump};
use super::status::spawn_status_poller;
use super::{ChatPane, Lens, OrionApp};

impl OrionApp {
    pub(super) fn set_lens(&mut self, lens: Lens, cx: &mut impl gpui_kit::AppContext) {
        self.lens_book.set(self.focused_pane.as_deref(), lens);
        match lens {
            // The chat is the lens the reader is looking at: their next word
            // belongs in its box.
            Lens::Chat => {
                self.chat_view.update(cx, |view, _cx| view.take_focus());
            }
            // The terminal takes the keyboard too: the reader's keystrokes go
            // to the agent without a click first.
            Lens::Terminal => {
                orion_core::trace::record(orion_core::trace::Event::TerminalTabSelected);
                self.terminal_pane.update(cx, |view, _cx| view.take_focus());
            }
            Lens::Changes => {}
        }
    }

    /// What the chat asks for: the Terminal Lens has the whole output, and
    /// the Changes Lens opens the file. The split canvas answers for its own
    /// pane, not for the focused one.
    pub(super) fn handle_chat_event(&mut self, event: &ChatEvent, pane: ChatPane, cx: &mut App) {
        match event {
            ChatEvent::ShowTerminal => match pane {
                ChatPane::Focused => self.set_lens(Lens::Terminal, cx),
                ChatPane::Split => {
                    if let Some(split_pane) = self.split_attached_pane.clone() {
                        self.lens_book.set(Some(&split_pane), Lens::Terminal);
                    }
                }
            },
            ChatEvent::FocusTerminal { id } => {
                // A runtime terminal is not a session pane: the daemon's
                // `pane-open` verb finds it in the runtime registry, and its
                // output reaches the shell as `pty-data` frames carrying that
                // id. The Terminal Lens takes it; the chat keeps its own pane,
                // because a runtime terminal has no conversation to read.
                if let Some(pane) = self.engine.pane_by_id(id.as_str()) {
                    let (pty_rx, sink) = pty_sink();
                    if pane
                        .attach("gpu-terminal", sink, Role::Interact, 120, 32, false)
                        .is_ok()
                    {
                        let terminal_pane = self.terminal_pane.clone();
                        terminal_pane.update(cx, |view, cx| {
                            view.set_pane(Arc::clone(&pane));
                            cx.notify();
                        });
                        // The session pane is not what the Terminal Lens shows
                        // any more, so the lens must attach it again when the
                        // reader goes back to the agent.
                        self.attached_pane = None;
                        // The pump: the focused terminal's output goes to the
                        // grid, and the generation stops the pane left behind.
                        let generation = Arc::clone(&self.attach_generation);
                        spawn_pty_pump(terminal_pane.clone(), pty_rx, Arc::clone(&generation), cx);
                        spawn_status_poller(terminal_pane, pane, generation, cx);
                    }
                }
                self.set_lens(Lens::Terminal, cx);
            }
            ChatEvent::OpenFile(path) => {
                match pane {
                    ChatPane::Focused => self.set_lens(Lens::Changes, cx),
                    ChatPane::Split => {
                        if let Some(split_pane) = self.split_attached_pane.clone() {
                            self.lens_book.set(Some(&split_pane), Lens::Changes);
                        }
                    }
                }
                // The tree does the revealing, not the reader alone: it expands
                // the file's ancestor folders, selects the row and opens the
                // file, so the tree and the reader agree on what is shown.
                let tree = match pane {
                    ChatPane::Focused => self.file_tree.clone(),
                    ChatPane::Split => self.split_file_tree.clone(),
                };
                tree.update(cx, |tree, cx| tree.reveal(cx, path.clone()));
            }
        }
    }
}

impl OrionApp {
    pub(super) fn current_lens(&self) -> Lens {
        #[cfg(debug_assertions)]
        {
            if std::env::var("ORION_INITIAL_LENS").ok().as_deref() == Some("terminal") {
                return Lens::Terminal;
            }
        }
        self.lens_book.lens_for(self.focused_pane.as_deref())
    }
}

impl OrionApp {
    pub(super) fn set_lens_from_menu(&mut self, lens: Lens, cx: &mut Context<Self>) {
        self.set_lens(lens, cx);
        cx.notify();
    }
}

impl OrionApp {
    /// Whether a modal (settings, new workspace, shell picker) is open: the
    /// shell shortcuts leave the keyboard to it, as search focus does.
    pub(super) fn any_modal_open(&self, cx: &App) -> bool {
        self.settings.read(cx).is_open()
            || self.new_workspace.read(cx).is_open()
            || self.shell_picker.read(cx).is_open()
    }
}
