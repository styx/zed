//! `openscad`'s errors and warnings as editor diagnostics, in the files they
//! point at.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui::{App, Entity, WeakEntity};
use language::{
    Diagnostic, DiagnosticEntry, DiagnosticSeverity, LanguageServerId, PointUtf16, Unclipped,
};
use project::Project;
use util::ResultExt as _;

use crate::messages::{Message, MessageKind, SourceFile};

/// What diagnostics name as their source.
pub const SOURCE: &str = "openscad";

pub type Entry = DiagnosticEntry<Unclipped<PointUtf16>>;

/// The diagnostics one preview publishes. They live under a language
/// server id of their own, so they never replace a language server's, nor
/// another preview's.
pub struct ModelDiagnostics {
    project: WeakEntity<Project>,
    server_id: LanguageServerId,
    /// The files that have diagnostics from this preview.
    published: BTreeSet<PathBuf>,
}

impl ModelDiagnostics {
    pub fn new(project: &Entity<Project>, cx: &App) -> Self {
        Self {
            project: project.downgrade(),
            server_id: project.read(cx).languages().next_language_server_id(),
            published: BTreeSet::new(),
        }
    }

    /// Replaces the diagnostics of the last run of the file at `root` with
    /// those in `messages`. Files outside the project are left out.
    pub fn publish(&mut self, messages: &[Message], root: &Path, cx: &mut App) {
        let Some(project) = self.project.upgrade() else {
            return;
        };
        let lsp_store = project.read(cx).lsp_store();
        lsp_store.update(cx, |store, cx| {
            let Some(local) = store.as_local_mut() else {
                return;
            };
            let mut by_file =
                diagnostics_by_file(messages, root, || local.next_diagnostic_group_id());
            by_file.retain(|path, _| project.read(cx).find_worktree(path, cx).is_some());
            let fixed = self
                .published
                .iter()
                .filter(|path| !by_file.contains_key(*path))
                .map(|path| (path.clone(), Vec::new()))
                .collect::<Vec<_>>();
            self.published = by_file.keys().cloned().collect();
            for (path, entries) in fixed.into_iter().chain(by_file) {
                store
                    .update_diagnostic_entries(self.server_id, path, None, None, entries, cx)
                    .log_err();
            }
        });
    }

    /// Removes all of this preview's diagnostics.
    pub fn clear(&mut self, cx: &mut App) {
        self.publish(&[], Path::new(""), cx);
    }
}

/// The diagnostics in `messages`, by absolute path, for a run of the file
/// at `root`. Messages that can't be placed in a file are left out. Each
/// diagnostic covers its whole line (`openscad` names no column) and is
/// its own group, numbered by `next_group_id`.
pub fn diagnostics_by_file(
    messages: &[Message],
    root: &Path,
    mut next_group_id: impl FnMut() -> usize,
) -> BTreeMap<PathBuf, Vec<Entry>> {
    let mut by_file = BTreeMap::<PathBuf, Vec<Entry>>::new();
    let placed = messages.iter().filter_map(|message| {
        let severity = match message.kind {
            MessageKind::Error => DiagnosticSeverity::ERROR,
            MessageKind::Warning => DiagnosticSeverity::WARNING,
            MessageKind::Trace | MessageKind::Echo | MessageKind::Output => return None,
        };
        Some((message, severity, message.location.as_ref()?))
    });
    for (message, severity, location) in placed {
        let (path, is_disk_based) = match &location.file {
            SourceFile::Root => (root.to_path_buf(), false),
            // openscad reads other files from disk, so Zed shifts these
            // over unsaved edits.
            SourceFile::Path(path) => (absolute(path, root), true),
        };
        let row = location.line - 1;
        by_file.entry(path).or_default().push(DiagnosticEntry::new(
            Unclipped(PointUtf16::new(row, 0))..Unclipped(PointUtf16::new(row, u32::MAX)),
            Diagnostic {
                source: Some(SOURCE.to_string()),
                severity,
                message: message.text.as_str().into(),
                group_id: next_group_id(),
                is_primary: true,
                is_disk_based,
                ..Diagnostic::default()
            },
        ));
    }
    by_file
}

/// `openscad` names files relative to its working directory, the root
/// file's directory.
fn absolute(path: &Path, root: &Path) -> PathBuf {
    let directory = root.parent().unwrap_or(root);
    util::paths::normalize_path(&directory.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Location;

    /// Group ids from 10 up.
    fn groups() -> impl FnMut() -> usize {
        let mut next = 10;
        move || {
            next += 1;
            next - 1
        }
    }

    fn message(kind: MessageKind, text: &str, file: SourceFile, line: u32) -> Message {
        Message {
            kind,
            text: text.to_string(),
            location: Some(Location { file, line }),
        }
    }

    /// The (row, severity, message, disk based, group) of each entry.
    fn described(entries: &[Entry]) -> Vec<(u32, DiagnosticSeverity, &str, bool, usize)> {
        entries
            .iter()
            .map(|entry| {
                assert_eq!(entry.range.start.0.column, 0);
                assert_eq!(entry.range.end.0.row, entry.range.start.0.row);
                assert_eq!(entry.range.end.0.column, u32::MAX);
                assert_eq!(entry.diagnostic.source.as_deref(), Some(SOURCE));
                assert!(entry.diagnostic.is_primary);
                (
                    entry.range.start.0.row,
                    entry.diagnostic.severity,
                    entry.diagnostic.message.as_str(),
                    entry.diagnostic.is_disk_based,
                    entry.diagnostic.group_id,
                )
            })
            .collect()
    }

    #[test]
    fn errors_and_warnings_go_to_their_lines() {
        let root = Path::new("/work/model.scad");
        let messages = [
            message(MessageKind::Warning, "unknown", SourceFile::Root, 2),
            message(MessageKind::Error, "syntax error", SourceFile::Root, 1),
        ];
        let by_file = diagnostics_by_file(&messages, root, groups());
        assert_eq!(by_file.keys().collect::<Vec<_>>(), vec![root]);
        assert_eq!(
            described(&by_file[root]),
            vec![
                (1, DiagnosticSeverity::WARNING, "unknown", false, 10),
                (0, DiagnosticSeverity::ERROR, "syntax error", false, 11),
            ]
        );
    }

    #[test]
    fn other_files_are_read_from_disk_and_found_from_the_root() {
        let root = Path::new("/work/model.scad");
        let messages = [
            message(
                MessageKind::Warning,
                "relative",
                SourceFile::Path("sub/../parts/a.scad".into()),
                3,
            ),
            message(
                MessageKind::Error,
                "absolute",
                SourceFile::Path("/lib/b.scad".into()),
                4,
            ),
        ];
        let by_file = diagnostics_by_file(&messages, root, groups());
        assert_eq!(
            described(&by_file[Path::new("/work/parts/a.scad")]),
            vec![(2, DiagnosticSeverity::WARNING, "relative", true, 10)]
        );
        assert_eq!(
            described(&by_file[Path::new("/lib/b.scad")]),
            vec![(3, DiagnosticSeverity::ERROR, "absolute", true, 11)]
        );
        assert_eq!(by_file.len(), 2);
    }

    #[test]
    fn echoes_traces_output_and_unplaced_messages_are_left_out() {
        let root = Path::new("/work/model.scad");
        let mut messages = vec![
            message(MessageKind::Echo, "echo", SourceFile::Root, 1),
            message(MessageKind::Trace, "called by", SourceFile::Root, 1),
            message(MessageKind::Output, "output", SourceFile::Root, 1),
        ];
        messages.push(Message {
            kind: MessageKind::Error,
            text: "nowhere".to_string(),
            location: None,
        });
        assert!(diagnostics_by_file(&messages, root, groups()).is_empty());
    }
}
