//! Interactive `ratatui` + `crossterm` TUI and non-interactive summary for
//! human review of Tier 0 Curator proposals (`vaultrelay review`).
//!
//! Keybindings:
//! - `Up`/`Down` or `j`/`k`: navigate proposals
//! - `y`: approve & promote (+ commit if git repo)
//! - `s`: approve, supersede conflicting notes, & commit
//! - `d`: discard proposal
//! - `e`: open proposal JSON in `$EDITOR`
//! - `q` / `Esc`: quit (restoring terminal state cleanly)
//!
//! Owned in Phase 2 by `coder-workflow`.

use std::io::{self, Stdout};
use std::process::Command;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Terminal;

use crate::config::VaultConfig;
use crate::curator::{approve_proposal, discard_proposal, list_proposals, proposal_file_path};
use crate::types::{Proposal, ProposalStatus, VaultError, VaultResult};

/// Kind of a single rendered line in the proposal diff preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Header,
    Added,
    Removed,
    Context,
}

/// Single line of a colored diff preview for `vaultrelay review`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

/// Entrypoint for `vaultrelay review [--non-interactive]`.
pub fn run_review(config: &VaultConfig, non_interactive: bool) -> VaultResult<()> {
    let pending = load_pending_proposals(config)?;
    if non_interactive {
        print!("{}", format_non_interactive_proposals(&pending));
        return Ok(());
    }

    if pending.is_empty() {
        println!("No pending proposals to review. Run `vaultrelay curate` first.");
        return Ok(());
    }

    run_interactive_tui(config, pending)
}

/// Formats pending proposals for non-interactive CI / script usage.
pub fn format_non_interactive_proposals(proposals: &[Proposal]) -> String {
    if proposals.is_empty() {
        return "No pending proposals.\n".to_string();
    }

    let mut out = format!("Pending proposals ({}):\n", proposals.len());
    for prop in proposals {
        let project = prop.project.as_deref().unwrap_or("-");
        let conflict_note = if prop.conflicts_with.is_empty() {
            String::new()
        } else {
            format!(" [CONFLICTS: {}]", prop.conflicts_with.join(", "))
        };
        out.push_str(&format!(
            "  - {} [{}] (project: {}) \"{}\" -> {} ({} source(s)){}\n",
            prop.id,
            prop.kind,
            project,
            prop.title,
            prop.target_path,
            prop.source_inbox_files.len(),
            conflict_note
        ));
    }
    out
}

/// Builds a human-readable diff preview for a proposal against existing/conflicting notes.
pub fn build_diff_lines(config: &VaultConfig, proposal: &Proposal) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    lines.push(DiffLine {
        kind: DiffLineKind::Header,
        text: format!("+++ {}", proposal.target_path),
    });

    let target_abs = config.vault_root.join(&proposal.target_path);
    if target_abs.exists() {
        if let Ok(existing) = std::fs::read_to_string(&target_abs) {
            lines.push(DiffLine {
                kind: DiffLineKind::Header,
                text: format!("--- {} (existing)", proposal.target_path),
            });
            for line in existing.lines().take(25) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Removed,
                    text: format!("- {line}"),
                });
            }
        }
    }

    lines.push(DiffLine {
        kind: DiffLineKind::Header,
        text: "@@ promoted note preview @@".to_string(),
    });
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: "+ ---".to_string(),
    });
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: format!("+ title: \"{}\"", proposal.title),
    });
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: "+ status: active".to_string(),
    });
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: "+ trust: verified_human".to_string(),
    });
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: format!("+ kind: {}", proposal.kind),
    });
    if let Some(ref proj) = proposal.project {
        lines.push(DiffLine {
            kind: DiffLineKind::Added,
            text: format!("+ project: {proj}"),
        });
    }
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: "+ ---".to_string(),
    });
    lines.push(DiffLine {
        kind: DiffLineKind::Added,
        text: format!("+ # {}", proposal.title),
    });
    for body_line in proposal.summary.lines() {
        lines.push(DiffLine {
            kind: DiffLineKind::Added,
            text: format!("+ {body_line}"),
        });
    }

    if !proposal.conflicts_with.is_empty() {
        lines.push(DiffLine {
            kind: DiffLineKind::Context,
            text: String::new(),
        });
        lines.push(DiffLine {
            kind: DiffLineKind::Header,
            text: "@@ conflict supersession preview (press 's') @@".to_string(),
        });
        for conflict in &proposal.conflicts_with {
            lines.push(DiffLine {
                kind: DiffLineKind::Header,
                text: format!("~~~ {conflict}"),
            });
            lines.push(DiffLine {
                kind: DiffLineKind::Removed,
                text: "- status: active".to_string(),
            });
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                text: "+ status: superseded".to_string(),
            });
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                text: format!("+ superseded_by: \"[[{}]]\"", proposal.title),
            });
        }
    }

    lines
}

fn load_pending_proposals(config: &VaultConfig) -> VaultResult<Vec<Proposal>> {
    Ok(list_proposals(config)?
        .into_iter()
        .filter(|p| p.status == ProposalStatus::Pending)
        .collect())
}

/// RAII guard guaranteeing terminal raw mode and alternate screen are always restored.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> VaultResult<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(VaultError::Io(err));
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(err) => {
                let _ = disable_raw_mode();
                let mut out = io::stdout();
                let _ = execute!(out, LeaveAlternateScreen);
                Err(VaultError::Io(err))
            }
        }
    }

    fn suspend_for_editor(&mut self) -> VaultResult<()> {
        disable_raw_mode()?;
        execute!(self.terminal.backend_mut(), LeaveAlternateScreen)?;
        self.terminal.show_cursor()?;
        Ok(())
    }

    fn resume_after_editor(&mut self) -> VaultResult<()> {
        enable_raw_mode()?;
        execute!(self.terminal.backend_mut(), EnterAlternateScreen)?;
        self.terminal.hide_cursor()?;
        self.terminal.clear()?;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

fn run_interactive_tui(config: &VaultConfig, mut proposals: Vec<Proposal>) -> VaultResult<()> {
    let mut guard = TerminalGuard::enter()?;
    let mut selected: usize = 0;
    let mut status_msg = String::from("Ready. Select a proposal and press y/s/d/e/q.");
    let mut status_is_error = false;

    loop {
        if proposals.is_empty() {
            selected = 0;
        } else if selected >= proposals.len() {
            selected = proposals.len() - 1;
        }

        let current_diff = proposals
            .get(selected)
            .map(|p| build_diff_lines(config, p))
            .unwrap_or_default();

        guard.terminal.draw(|frame| {
            let outer = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(10),
                    Constraint::Length(3),
                ])
                .split(frame.area());

            let header = Paragraph::new(Line::from(vec![
                Span::styled(
                    " VaultRelay Review ",
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("  {} pending proposal(s)", proposals.len())),
            ]))
            .block(Block::default().borders(Borders::ALL));
            frame.render_widget(header, outer[0]);

            let body_chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(35), Constraint::Percentage(65)])
                .split(outer[1]);

            let items: Vec<ListItem> = if proposals.is_empty() {
                vec![ListItem::new("No pending proposals (press q to quit)")]
            } else {
                proposals
                    .iter()
                    .map(|prop| {
                        let badge = if prop.conflicts_with.is_empty() {
                            ""
                        } else {
                            " [CONFLICT]"
                        };
                        ListItem::new(format!("[{}] {}{}", prop.kind, prop.title, badge))
                    })
                    .collect()
            };

            let mut list_state = ListState::default();
            if !proposals.is_empty() {
                list_state.select(Some(selected));
            }
            let list = List::new(items)
                .block(Block::default().title(" Proposals ").borders(Borders::ALL))
                .highlight_style(
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("> ");
            frame.render_stateful_widget(list, body_chunks[0], &mut list_state);

            let right_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(8), Constraint::Min(6)])
                .split(body_chunks[1]);

            let meta_lines = if let Some(prop) = proposals.get(selected) {
                let mut lines = vec![
                    Line::from(format!("ID:      {}", prop.id)),
                    Line::from(format!(
                        "Target:  {} (kind: {}, project: {})",
                        prop.target_path,
                        prop.kind,
                        prop.project.as_deref().unwrap_or("-")
                    )),
                    Line::from(format!(
                        "Sources: {}",
                        prop.source_inbox_files.join(", ")
                    )),
                ];
                if prop.conflicts_with.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "Conflicts: none",
                        Style::default().fg(Color::Green),
                    )));
                } else {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "CONFLICT WARNING ({}): {}",
                            prop.conflicts_with.len(),
                            prop.conflicts_with.join(", ")
                        ),
                        Style::default()
                            .fg(Color::LightRed)
                            .add_modifier(Modifier::BOLD),
                    )));
                    lines.push(Line::from(Span::styled(
                        "Press 's' to approve & mark conflicting notes superseded.",
                        Style::default().fg(Color::Yellow),
                    )));
                }
                lines
            } else {
                vec![Line::from("All pending proposals processed.")]
            };

            let meta_widget = Paragraph::new(meta_lines)
                .block(Block::default().title(" Details ").borders(Borders::ALL))
                .wrap(Wrap { trim: false });
            frame.render_widget(meta_widget, right_chunks[0]);

            let diff_spans: Vec<Line> = current_diff
                .iter()
                .map(|dl| {
                    let style = match dl.kind {
                        DiffLineKind::Header => Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                        DiffLineKind::Added => Style::default().fg(Color::Green),
                        DiffLineKind::Removed => Style::default().fg(Color::Red),
                        DiffLineKind::Context => Style::default().fg(Color::Gray),
                    };
                    Line::from(Span::styled(dl.text.clone(), style))
                })
                .collect();

            let diff_widget = Paragraph::new(diff_spans)
                .block(Block::default().title(" Diff Preview ").borders(Borders::ALL))
                .wrap(Wrap { trim: false });
            frame.render_widget(diff_widget, right_chunks[1]);

            let footer_style = if status_is_error {
                Style::default().fg(Color::LightRed)
            } else {
                Style::default().fg(Color::Gray)
            };
            let footer = Paragraph::new(vec![
                Line::from(
                    " j/k or Up/Down: move | y: approve & commit | s: approve + supersede | d: discard | e: $EDITOR | q: quit ",
                ),
                Line::from(Span::styled(format!(" {status_msg}"), footer_style)),
            ])
            .block(Block::default().borders(Borders::ALL));
            frame.render_widget(footer, outer[2]);
        })?;

        if !event::poll(Duration::from_millis(200))? {
            continue;
        }
        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                break;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Down | KeyCode::Char('j') => {
                    if !proposals.is_empty() && selected + 1 < proposals.len() {
                        selected += 1;
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    selected = selected.saturating_sub(1);
                }
                KeyCode::Char('y') => {
                    if let Some(prop) = proposals.get(selected).cloned() {
                        match approve_proposal(config, &prop.id, false, true) {
                            Ok(applied) => {
                                status_msg =
                                    format!("Approved & promoted to {}", applied.target_path);
                                status_is_error = false;
                                proposals = load_pending_proposals(config)?;
                            }
                            Err(err) => {
                                status_msg = format!("Approve failed: {err}");
                                status_is_error = true;
                            }
                        }
                    }
                }
                KeyCode::Char('s') => {
                    if let Some(prop) = proposals.get(selected).cloned() {
                        match approve_proposal(config, &prop.id, true, true) {
                            Ok(applied) => {
                                status_msg = format!(
                                    "Approved & superseded {} conflict(s) -> {}",
                                    applied.conflicts_with.len(),
                                    applied.target_path
                                );
                                status_is_error = false;
                                proposals = load_pending_proposals(config)?;
                            }
                            Err(err) => {
                                status_msg = format!("Approve+supersede failed: {err}");
                                status_is_error = true;
                            }
                        }
                    }
                }
                KeyCode::Char('d') => {
                    if let Some(prop) = proposals.get(selected).cloned() {
                        match discard_proposal(config, &prop.id) {
                            Ok(_) => {
                                status_msg = format!("Discarded proposal {}", prop.id);
                                status_is_error = false;
                                proposals = load_pending_proposals(config)?;
                            }
                            Err(err) => {
                                status_msg = format!("Discard failed: {err}");
                                status_is_error = true;
                            }
                        }
                    }
                }
                KeyCode::Char('e') => {
                    if let Some(prop) = proposals.get(selected).cloned() {
                        let path = proposal_file_path(&config.vault_root, &prop.id)?;
                        guard.suspend_for_editor()?;
                        let edit_res = open_in_editor(&path);
                        guard.resume_after_editor()?;
                        match edit_res {
                            Ok(()) => {
                                status_msg = format!("Reloaded edited proposal {}", prop.id);
                                status_is_error = false;
                                proposals = load_pending_proposals(config)?;
                            }
                            Err(err) => {
                                status_msg = format!("Editor error: {err}");
                                status_is_error = true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(())
}

fn open_in_editor(path: &std::path::Path) -> VaultResult<()> {
    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .unwrap_or_else(|_| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });

    let mut parts = editor.split_whitespace();
    let program = parts
        .next()
        .ok_or_else(|| VaultError::Config("EDITOR environment variable is empty".to_string()))?;
    let extra_args: Vec<&str> = parts.collect();

    let status = Command::new(program)
        .args(extra_args)
        .arg(path)
        .status()
        .map_err(|e| {
            VaultError::Io(io::Error::new(
                e.kind(),
                format!("failed to launch '{program}': {e}"),
            ))
        })?;

    if !status.success() {
        return Err(VaultError::Curator(format!(
            "editor '{program}' exited with status {status}"
        )));
    }
    Ok(())
}
