//! Runs the `openscad` program to turn source text into binary STL, and to
//! list the customizer parameters it declares.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};

use futures::AsyncWriteExt as _;
use util::command::{Child, Stdio, new_command};

use crate::messages::{Message, parse_messages};
use crate::parameters::{Parameter, parse_parameters};

/// The environment variable that names the `openscad` program to run.
pub const BINARY_VARIABLE: &str = "OPENSCAD_BINARY";

/// The `openscad` program previews run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenScad {
    binary: PathBuf,
}

/// Why `openscad` gave no model.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(
        "`{0}` isn't installed. Install OpenSCAD from https://openscad.org/downloads.html, \
         or set {BINARY_VARIABLE} to the program's path"
    )]
    NotInstalled(String),
    #[error("couldn't run `{program}`: {error}")]
    Io { program: String, error: io::Error },
    /// What `openscad` said went wrong, naming the source `<stdin>`.
    #[error("{0}")]
    Failed(String),
}

/// What one run of `openscad` gave.
#[derive(Debug)]
pub struct Export {
    pub stl: Result<Vec<u8>, ExportError>,
    /// What it printed, also when it succeeded.
    pub messages: Vec<Message>,
}

impl OpenScad {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
        }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// `$OPENSCAD_BINARY` if set, else `openscad` from `PATH`.
    pub fn from_env() -> Self {
        Self::from_variable(std::env::var_os(BINARY_VARIABLE))
    }

    fn from_variable(variable: Option<OsString>) -> Self {
        match variable {
            Some(binary) if !binary.is_empty() => Self::new(binary),
            _ => Self::new("openscad"),
        }
    }

    /// Renders `source` to binary STL, with the `-D` `definitions`
    /// (`name=value`). Relative `include`, `use` and `import` paths resolve
    /// against `directory`. Dropping the future kills the process.
    pub async fn export_stl(
        &self,
        source: String,
        directory: Option<&Path>,
        definitions: &[String],
    ) -> Export {
        let mut arguments = definitions
            .iter()
            .flat_map(|definition| ["-D", definition.as_str()])
            .collect::<Vec<_>>();
        arguments.extend(["-o", "-", "--export-format", "binstl", "-"]);
        let (output, written) = match self.run(&arguments, source, directory).await {
            Ok(ran) => ran,
            Err(error) => {
                return Export {
                    stl: Err(error),
                    messages: Vec::new(),
                };
            }
        };
        let stderr = String::from_utf8_lossy(&output.stderr);
        // A program that exits without reading its input breaks the pipe:
        // what it printed says more than that.
        let stl = if output.status.success() {
            written
                .map(|()| output.stdout)
                .map_err(|error| self.io_error(error))
        } else {
            Err(ExportError::Failed(failure_message(&stderr, output.status)))
        };
        Export {
            stl,
            messages: parse_messages(&stderr),
        }
    }

    /// The customizer parameters `source` declares, with their values in
    /// the source. Dropping the future kills the process.
    pub async fn export_parameters(
        &self,
        source: String,
        directory: Option<&Path>,
    ) -> anyhow::Result<Vec<Parameter>> {
        let arguments = ["-o", "-", "--export-format", "param", "-"];
        let (output, written) = self.run(&arguments, source, directory).await?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ExportError::Failed(failure_message(&stderr, output.status)).into());
        }
        written.map_err(|error| self.io_error(error))?;
        parse_parameters(&String::from_utf8_lossy(&output.stdout))
    }

    /// Runs `openscad` with `arguments` on `source`: what it printed, and
    /// whether all of `source` was written to it.
    async fn run(
        &self,
        arguments: &[&str],
        source: String,
        directory: Option<&Path>,
    ) -> Result<(Output, io::Result<()>), ExportError> {
        let mut child = self.spawn(arguments, directory)?;
        let stdin = child.stdin.take();
        let write = async move {
            let mut stdin =
                stdin.ok_or_else(|| io::Error::other("the process has no standard input"))?;
            stdin.write_all(source.as_bytes()).await?;
            stdin.close().await
        };
        let (written, output) = futures::join!(write, child.output());
        Ok((output.map_err(|error| self.io_error(error))?, written))
    }

    fn spawn(&self, arguments: &[&str], directory: Option<&Path>) -> Result<Child, ExportError> {
        let mut command = new_command(&self.binary);
        command
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(directory) = directory {
            command.current_dir(directory);
        }
        command.spawn().map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ExportError::NotInstalled(self.binary.display().to_string()),
            _ => self.io_error(error),
        })
    }

    fn io_error(&self, error: io::Error) -> ExportError {
        ExportError::Io {
            program: self.binary.display().to_string(),
            error,
        }
    }
}

/// The line of `openscad`'s error output that says why it failed.
fn failure_message(stderr: &str, status: ExitStatus) -> String {
    let mut lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    if let Some(error) = lines.clone().find_map(|line| line.strip_prefix("ERROR: ")) {
        return error.to_string();
    }
    match lines.next_back() {
        Some(last) => last.to_string(),
        None => format!("openscad failed ({status})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn exit_status(code: i32) -> ExitStatus {
        std::os::unix::process::ExitStatusExt::from_raw(code << 8)
    }

    #[cfg(windows)]
    fn exit_status(code: i32) -> ExitStatus {
        std::os::windows::process::ExitStatusExt::from_raw(code as u32)
    }

    #[test]
    fn the_first_error_line_says_why() {
        let stderr = "ECHO: \"hi\"\n\
            WARNING: Ignoring unknown variable 'x' in file <stdin>, line 1\n\
            ERROR: Assertion 'false' failed: \"boom\" in file <stdin>, line 2\n\
            ERROR: a second error\n\
            TRACE: called by 'assert' in file <stdin>, line 2\n\
            Current top level object is empty.\n";
        assert_eq!(
            failure_message(stderr, exit_status(1)),
            "Assertion 'false' failed: \"boom\" in file <stdin>, line 2"
        );
    }

    #[test]
    fn without_an_error_line_the_last_line_says_why() {
        let stderr = "ECHO: \"hi\"\nCurrent top level object is not a 3D object.\n\n";
        assert_eq!(
            failure_message(stderr, exit_status(1)),
            "Current top level object is not a 3D object."
        );
    }

    #[test]
    fn silent_failures_give_the_exit_status() {
        let message = failure_message(" \n", exit_status(3));
        assert!(message.starts_with("openscad failed ("), "{message}");
        assert!(message.contains('3'), "{message}");
    }

    #[test]
    fn the_variable_names_the_binary_unless_empty() {
        assert_eq!(
            OpenScad::from_variable(Some("/opt/openscad/bin/openscad".into())),
            OpenScad::new("/opt/openscad/bin/openscad")
        );
        assert_eq!(
            OpenScad::from_variable(Some("".into())),
            OpenScad::new("openscad")
        );
        assert_eq!(OpenScad::from_variable(None), OpenScad::new("openscad"));
    }
}
