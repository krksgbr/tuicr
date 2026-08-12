//! Behavioral coverage for deterministic `:goto path:line` command navigation.
//! The fixture controls context expansion so success and rollback are both
//! exercised through the same App boundary used by the TUI.

use std::path::{Path, PathBuf};

use crate::app::*;
use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::syntax::SyntaxHighlighter;
use crate::theme::Theme;
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};

#[derive(Debug, Clone, Copy)]
enum ContextBehavior {
    Lines,
    Error,
    Unavailable,
}

struct GotoVcs {
    info: VcsInfo,
    total_lines: u32,
    context_behavior: ContextBehavior,
}

impl VcsBackend for GotoVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn get_working_tree_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }

    fn fetch_context_lines(
        &self,
        _path: &Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        if matches!(self.context_behavior, ContextBehavior::Error) {
            return Err(TuicrError::VcsCommand("context unavailable".to_string()));
        }

        Ok((start_line..=end_line.min(self.total_lines))
            .map(|line| DiffLine {
                origin: LineOrigin::Context,
                content: format!("line {line}"),
                old_lineno: Some(line),
                new_lineno: matches!(self.context_behavior, ContextBehavior::Lines).then_some(line),
                highlighted_spans: None,
            })
            .collect())
    }

    fn file_line_count(
        &self,
        _path: &Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> Result<u32> {
        Ok(self.total_lines)
    }
}

fn hunk(start: u32, count: u32) -> DiffHunk {
    let lines = (0..count)
        .map(|offset| DiffLine {
            origin: LineOrigin::Context,
            content: format!("line {}", start + offset),
            old_lineno: Some(start + offset),
            new_lineno: Some(start + offset),
            highlighted_spans: None,
        })
        .collect();
    DiffHunk {
        header: format!("@@ -{start},{count} +{start},{count} @@"),
        lines,
        old_start: start,
        old_count: count,
        new_start: start,
        new_count: count,
    }
}

fn deleted_hunk(line: u32) -> DiffHunk {
    DiffHunk {
        header: format!("@@ -{line} +{line},0 @@"),
        lines: vec![DiffLine {
            origin: LineOrigin::Deletion,
            content: "deleted".to_string(),
            old_lineno: Some(line),
            new_lineno: None,
            highlighted_spans: None,
        }],
        old_start: line,
        old_count: 1,
        new_start: line,
        new_count: 0,
    }
}

fn diff_file(
    old_path: Option<&str>,
    new_path: Option<&str>,
    status: FileStatus,
    hunks: Vec<DiffHunk>,
) -> DiffFile {
    let content_hash = DiffFile::compute_content_hash(&hunks);
    DiffFile {
        old_path: old_path.map(PathBuf::from),
        new_path: new_path.map(PathBuf::from),
        status,
        hunks,
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash,
    }
}

fn modified_file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
    diff_file(None, Some(path), FileStatus::Modified, hunks)
}

fn app_with(files: Vec<DiffFile>, total_lines: u32) -> App {
    app_with_context_behavior(files, total_lines, ContextBehavior::Lines)
}

fn app_with_context_behavior(
    files: Vec<DiffFile>,
    total_lines: u32,
    context_behavior: ContextBehavior,
) -> App {
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("/tmp"),
        head_commit: "head".into(),
        branch_name: Some("main".into()),
        vcs_type: VcsType::Git,
    };
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    let mut app = App::build(
        Box::new(GotoVcs {
            info: vcs_info.clone(),
            total_lines,
            context_behavior,
        }),
        vcs_info,
        Theme::dark(),
        None,
        false,
        files,
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build test app");
    app.diff_state.viewport_height = 6;
    app
}

fn submit_command(app: &mut App, command: &str) {
    app.enter_command_mode();
    app.command_buffer = command.to_string();
    crate::handler::handle_command_action(app, crate::input::Action::SubmitInput);
}

fn file_idx(app: &App, path: &str) -> usize {
    app.diff_files
        .iter()
        .position(|file| file.display_path() == Path::new(path))
        .expect("missing fixture file")
}

fn mark_hunk_reviewed(app: &mut App, file_idx: usize, hunk_idx: usize) {
    app.diff_state.cursor_line = app
        .hunk_header_line(file_idx, hunk_idx)
        .expect("missing hunk header");
    app.toggle_hunk_reviewed();
}

fn cursor_new_line(app: &App) -> Option<u32> {
    match app.line_annotations.get(app.diff_state.cursor_line)? {
        AnnotatedLine::DiffLine { new_lineno, .. }
        | AnnotatedLine::SideBySideLine { new_lineno, .. } => *new_lineno,
        AnnotatedLine::ExpandedContext { gap_id, line_idx } => {
            app.get_expanded_line(gap_id, *line_idx)?.new_lineno
        }
        _ => None,
    }
}

#[test]
fn goto_selects_and_reveals_an_exact_target_file_line() {
    let mut app = app_with(
        vec![
            modified_file("README.md", vec![hunk(1, 2)]),
            modified_file("Sources/YttyCLI/main.swift", vec![hunk(275, 2)]),
        ],
        300,
    );
    let target_path = PathBuf::from("Sources/YttyCLI/main.swift");
    app.file_visibility_overrides
        .insert(target_path.clone(), true);
    app.rebuild_annotations();

    submit_command(&mut app, "goto Sources/YttyCLI/main.swift:275");

    assert_eq!(app.input_mode, InputMode::Normal);
    assert_eq!(
        app.current_file().map(DiffFile::display_path),
        Some(&target_path)
    );
    assert!(!app.is_file_collapsed(app.current_file().expect("target file")));
    assert_eq!(cursor_new_line(&app), Some(275));
    assert!(app.is_cursor_visible());
    assert_eq!(app.focused_panel, FocusedPanel::Diff);
}

#[test]
fn goto_reveals_only_the_reviewed_sections_needed_for_a_context_gap() {
    let mut app = app_with(
        vec![modified_file(
            "src/target.rs",
            vec![hunk(10, 1), hunk(50, 1), hunk(90, 1)],
        )],
        100,
    );
    let target_idx = file_idx(&app, "src/target.rs");
    for hunk_idx in 0..3 {
        mark_hunk_reviewed(&mut app, target_idx, hunk_idx);
    }
    app.toggle_reviewed_for_file_idx(target_idx, false);

    submit_command(&mut app, "goto src/target.rs:30");

    assert_eq!(cursor_new_line(&app), Some(30));
    assert!(!app.is_file_collapsed(&app.diff_files[target_idx]));
    assert!(!app.is_hunk_collapsed(target_idx, 0));
    assert!(!app.is_hunk_collapsed(target_idx, 1));
    assert!(app.is_hunk_collapsed(target_idx, 2));
    let target_path = PathBuf::from("src/target.rs");
    assert!(app.session.is_file_reviewed(&target_path));
    for hunk_idx in 0..3 {
        let key = app.diff_files[target_idx]
            .hunk_review_key(hunk_idx)
            .expect("hunk key");
        assert!(
            app.session.is_hunk_reviewed(&target_path, &key),
            "hunk {hunk_idx} review state changed"
        );
    }
}

fn app_for_failed_context_goto(context_behavior: ContextBehavior) -> App {
    let mut app = app_with_context_behavior(
        vec![
            modified_file("src/current.rs", vec![hunk(1, 3)]),
            modified_file("nested/target.rs", vec![hunk(10, 1), hunk(50, 1)]),
        ],
        60,
        context_behavior,
    );
    let target_idx = file_idx(&app, "nested/target.rs");
    mark_hunk_reviewed(&mut app, target_idx, 0);
    mark_hunk_reviewed(&mut app, target_idx, 1);
    app.toggle_reviewed_for_file_idx(target_idx, false);

    let gap_id = GapId {
        file_idx: target_idx,
        hunk_idx: 1,
    };
    app.expanded_top.insert(
        gap_id,
        vec![DiffLine {
            origin: LineOrigin::Context,
            content: "existing line 11".to_string(),
            old_lineno: Some(11),
            new_lineno: Some(11),
            highlighted_spans: None,
        }],
    );
    app.rebuild_annotations();

    let current_idx = file_idx(&app, "src/current.rs");
    app.jump_to_file(current_idx);
    app.diff_state.cursor_line = app.calculate_file_scroll_offset(current_idx);
    app.diff_state.scroll_offset = 1;
    app.focused_panel = FocusedPanel::FileList;
    app.file_list_state.list_state.select(Some(0));
    *app.file_list_state.list_state.offset_mut() = 1;
    app.primed_walk_next = true;
    app.primed_walk_prev = true;
    app.down_released_since_arm = true;
    app.up_released_since_arm = true;
    app.expanded_dirs.remove("nested");
    app
}

#[test]
fn failed_context_goto_restores_navigation_visibility_and_expansion_state() {
    for (behavior, expected_error) in [
        (ContextBehavior::Error, "could not expand context"),
        (
            ContextBehavior::Unavailable,
            "unavailable in the displayed diff",
        ),
    ] {
        let mut app = app_for_failed_context_goto(behavior);
        let target_idx = file_idx(&app, "nested/target.rs");
        let gap_id = GapId {
            file_idx: target_idx,
            hunk_idx: 1,
        };
        let before_cursor = app.diff_state.cursor_line;

        submit_command(&mut app, "goto nested/target.rs:30");

        assert_eq!(
            app.current_file().map(DiffFile::display_path),
            Some(&PathBuf::from("src/current.rs")),
            "{behavior:?}"
        );
        assert_eq!(app.diff_state.cursor_line, before_cursor, "{behavior:?}");
        assert_eq!(app.diff_state.scroll_offset, 1, "{behavior:?}");
        assert_eq!(app.focused_panel, FocusedPanel::FileList, "{behavior:?}");
        assert_eq!(
            app.file_list_state.list_state.selected(),
            Some(0),
            "{behavior:?}"
        );
        assert_eq!(app.file_list_state.list_state.offset(), 1, "{behavior:?}");
        assert!(app.primed_walk_next, "{behavior:?}");
        assert!(app.primed_walk_prev, "{behavior:?}");
        assert!(app.down_released_since_arm, "{behavior:?}");
        assert!(app.up_released_since_arm, "{behavior:?}");
        assert!(!app.expanded_dirs.contains("nested"), "{behavior:?}");
        assert!(
            app.is_file_collapsed(&app.diff_files[target_idx]),
            "{behavior:?}"
        );
        assert!(app.is_hunk_collapsed(target_idx, 0), "{behavior:?}");
        assert!(app.is_hunk_collapsed(target_idx, 1), "{behavior:?}");
        assert!(
            !app.file_visibility_overrides
                .contains_key(Path::new("nested/target.rs")),
            "{behavior:?}"
        );
        assert!(
            !app.hunk_visibility_overrides
                .contains_key(Path::new("nested/target.rs")),
            "{behavior:?}"
        );
        let restored_context = app.expanded_top.get(&gap_id).expect("existing expansion");
        assert_eq!(restored_context.len(), 1, "{behavior:?}");
        assert_eq!(restored_context[0].new_lineno, Some(11), "{behavior:?}");
        assert!(
            app.message
                .as_ref()
                .is_some_and(|message| message.content.contains(expected_error)),
            "{behavior:?}"
        );
    }
}

#[test]
fn goto_uses_the_new_displayed_path_for_a_renamed_file() {
    let mut app = app_with(
        vec![
            modified_file("src/current.rs", vec![hunk(1, 1)]),
            diff_file(
                Some("src/old.rs"),
                Some("src/new.rs"),
                FileStatus::Renamed,
                vec![hunk(20, 1)],
            ),
        ],
        30,
    );

    submit_command(&mut app, "goto src/old.rs:20");
    assert!(
        app.message
            .as_ref()
            .is_some_and(|message| message.content.contains("no displayed file matches"))
    );

    submit_command(&mut app, "goto src/new.rs:20");
    assert_eq!(
        app.current_file().map(DiffFile::display_path),
        Some(&PathBuf::from("src/new.rs"))
    );
    assert_eq!(cursor_new_line(&app), Some(20));
}

#[test]
fn goto_rejects_a_deleted_file_as_having_no_new_side() {
    let mut app = app_with(
        vec![diff_file(
            Some("src/deleted.rs"),
            None,
            FileStatus::Deleted,
            vec![deleted_hunk(12)],
        )],
        20,
    );
    let before_cursor = app.diff_state.cursor_line;

    submit_command(&mut app, "goto src/deleted.rs:12");

    assert_eq!(app.diff_state.cursor_line, before_cursor);
    assert!(app.message.as_ref().is_some_and(|message| {
        message
            .content
            .contains("deleted and has no new-side lines")
    }));
}

#[test]
fn goto_rejects_invalid_and_unreachable_targets_without_navigation() {
    let mut app = app_with(
        vec![
            modified_file("src/current.rs", vec![hunk(1, 2)]),
            modified_file("src/target.rs", vec![hunk(10, 2)]),
        ],
        20,
    );
    let before = (
        app.diff_state.current_file_idx,
        app.diff_state.cursor_line,
        app.diff_state.scroll_offset,
    );

    for (command, expected_error) in [
        ("goto", "Usage: :goto"),
        ("goto src/target.rs", "Usage: :goto"),
        ("goto src/target.rs:0", "positive integer"),
        ("goto src/target.rs:nope", "positive integer"),
        ("goto missing.rs:10", "no displayed file matches"),
        ("goto src/target.rs:99", "not reachable"),
    ] {
        submit_command(&mut app, command);
        assert_eq!(
            (
                app.diff_state.current_file_idx,
                app.diff_state.cursor_line,
                app.diff_state.scroll_offset,
            ),
            before,
            "{command}"
        );
        assert!(
            app.message
                .as_ref()
                .is_some_and(|message| message.content.contains(expected_error)),
            "{command}"
        );
    }
}

#[test]
fn goto_rejects_ambiguous_display_paths_without_navigation() {
    let mut app = app_with(
        vec![
            modified_file("src/current.rs", vec![hunk(1, 2)]),
            modified_file("src/shared.rs", vec![hunk(10, 1)]),
            modified_file("src/shared.rs", vec![hunk(20, 1)]),
        ],
        30,
    );
    let before = app.diff_state.current_file_idx;

    submit_command(&mut app, "goto src/shared.rs:10");

    assert_eq!(app.diff_state.current_file_idx, before);
    assert!(
        app.message
            .as_ref()
            .is_some_and(|message| message.content.contains("matches 2 displayed files"))
    );
}

#[test]
fn goto_prefix_collision_remains_an_unknown_command() {
    let mut app = app_with(vec![modified_file("src/current.rs", vec![hunk(1, 1)])], 1);
    let before_cursor = app.diff_state.cursor_line;

    submit_command(&mut app, "gotofile src/current.rs:1");

    assert_eq!(app.diff_state.cursor_line, before_cursor);
    assert_eq!(
        app.message.as_ref().map(|message| message.content.as_str()),
        Some("Unknown command: gotofile src/current.rs:1")
    );
}

#[test]
fn goto_appears_in_command_completion() {
    let mut app = app_with(vec![modified_file("src/current.rs", vec![hunk(1, 1)])], 1);
    app.enter_command_mode();
    app.command_buffer = "go".to_string();

    crate::handler::handle_command_action(&mut app, crate::input::Action::CompleteCommand);

    assert_eq!(app.command_buffer, "goto");
}
