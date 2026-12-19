//! What `openscad` prints on standard error, one message per line:
//! `WARNING: Ignoring unknown variable "x" in file <stdin>, line 2`.

use std::path::PathBuf;

/// One line of `openscad`'s output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    /// The line without its group and location.
    pub text: String,
    pub location: Option<Location>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Error,
    Warning,
    /// Where the error before it was called from.
    Trace,
    Echo,
    /// Anything else: statistics, the render summary.
    Output,
}

/// Where in the source a message points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub file: SourceFile,
    /// Counted from 1, as `openscad` does.
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceFile {
    /// The file being previewed, which `openscad` reads from stdin.
    Root,
    /// Another file, as `openscad` names it: relative to the root file's
    /// directory, or absolute.
    Path(PathBuf),
}

/// `openscad` names its input this when it reads it from stdin.
const STDIN: &str = "<stdin>";

const GROUPS: &[(&str, MessageKind)] = &[
    ("ERROR", MessageKind::Error),
    ("PARSER-ERROR", MessageKind::Error),
    ("EXPORT-ERROR", MessageKind::Error),
    ("WARNING", MessageKind::Warning),
    ("DEPRECATED", MessageKind::Warning),
    ("FONT-WARNING", MessageKind::Warning),
    ("EXPORT-WARNING", MessageKind::Warning),
    ("TRACE", MessageKind::Trace),
    ("ECHO", MessageKind::Echo),
];

pub fn parse_messages(stderr: &str) -> Vec<Message> {
    stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(parse_message)
        .collect()
}

fn parse_message(line: &str) -> Message {
    let (kind, text) = GROUPS
        .iter()
        .find_map(|(group, kind)| {
            let text = line.strip_prefix(group)?.strip_prefix(": ")?;
            Some((*kind, text))
        })
        .unwrap_or((MessageKind::Output, line));
    let (text, location) = match split_location(text) {
        Some((text, location)) => (text, Some(location)),
        None => (text, None),
    };
    Message {
        kind,
        text: text.to_string(),
        location,
    }
}

/// Splits `text in file <path>, line <n>` into the text and the location.
fn split_location(text: &str) -> Option<(&str, Location)> {
    let (text, location) = text.rsplit_once(" in file ")?;
    let (file, line) = location.rsplit_once(", line ")?;
    let line = line.parse().ok().filter(|line| *line > 0)?;
    let file = match file {
        STDIN => SourceFile::Root,
        path => SourceFile::Path(path.into()),
    };
    Some((text, Location { file, line }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn located(kind: MessageKind, text: &str, file: SourceFile, line: u32) -> Message {
        Message {
            kind,
            text: text.to_string(),
            location: Some(Location { file, line }),
        }
    }

    fn unlocated(kind: MessageKind, text: &str) -> Message {
        Message {
            kind,
            text: text.to_string(),
            location: None,
        }
    }

    #[test]
    fn messages_name_their_group_and_location() {
        let stderr = "ECHO: \"hi\"\n\
            WARNING: Ignoring unknown variable \"zz\" in file <stdin>, line 2\n\
            ERROR: Parser error: syntax error in file sub/broken.scad, line 14\n\
            TRACE: called by 'assert' in file /usr/share/openscad/libraries/a.scad, line 3\n\
            Current top level object is empty.\n";
        assert_eq!(
            parse_messages(stderr),
            vec![
                unlocated(MessageKind::Echo, "\"hi\""),
                located(
                    MessageKind::Warning,
                    "Ignoring unknown variable \"zz\"",
                    SourceFile::Root,
                    2
                ),
                located(
                    MessageKind::Error,
                    "Parser error: syntax error",
                    SourceFile::Path("sub/broken.scad".into()),
                    14
                ),
                located(
                    MessageKind::Trace,
                    "called by 'assert'",
                    SourceFile::Path("/usr/share/openscad/libraries/a.scad".into()),
                    3
                ),
                unlocated(MessageKind::Output, "Current top level object is empty."),
            ]
        );
    }

    #[test]
    fn every_group_has_a_kind() {
        let kinds = parse_messages(
            "PARSER-ERROR: a\nEXPORT-ERROR: b\nDEPRECATED: c\nFONT-WARNING: d\n\
             EXPORT-WARNING: e\nGeometries in cache: 1\n",
        )
        .into_iter()
        .map(|message| (message.kind, message.text))
        .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                (MessageKind::Error, "a".to_string()),
                (MessageKind::Error, "b".to_string()),
                (MessageKind::Warning, "c".to_string()),
                (MessageKind::Warning, "d".to_string()),
                (MessageKind::Warning, "e".to_string()),
                (MessageKind::Output, "Geometries in cache: 1".to_string()),
            ]
        );
    }

    #[test]
    fn only_the_last_location_counts() {
        assert_eq!(
            parse_messages(
                "WARNING: \"x\" was assigned on line 1 but was overwritten in file <stdin>, line 2"
            ),
            vec![located(
                MessageKind::Warning,
                "\"x\" was assigned on line 1 but was overwritten",
                SourceFile::Root,
                2
            )]
        );
    }

    #[test]
    fn locations_without_a_file_or_line_are_kept_in_the_text() {
        let lines = [
            "WARNING: Can't open import file '/a/nope.stl', import() at line 2",
            "WARNING: something on line 4",
            "ERROR: something location unknown",
            "WARNING: odd in file <stdin>, line two",
            "WARNING: odd in file <stdin>, line 0",
        ];
        for line in lines {
            let messages = parse_messages(line);
            assert_eq!(messages.len(), 1, "{line}");
            assert_eq!(messages[0].location, None, "{line}");
            assert!(line.ends_with(&messages[0].text), "{line}");
        }
    }

    #[test]
    fn blank_lines_and_line_endings_are_dropped() {
        assert_eq!(
            parse_messages("\r\nECHO: 1\r\n\n  \nECHO: 2"),
            vec![
                unlocated(MessageKind::Echo, "1"),
                unlocated(MessageKind::Echo, "2"),
            ]
        );
    }
}
