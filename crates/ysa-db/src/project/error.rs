//! Errors shared by project consumers.

use std::{fmt, io};
use ysa_diagnostics::Diagnostic;

/// A build-script or project-loading failure.
#[derive(Debug)]
pub enum ProjectError {
    /// Invalid project configuration.
    Config(String),
    /// Source-located build-script errors.
    Diagnostics(Vec<Diagnostic>),
    /// A source or dependency could not be read.
    Io(io::Error),
    /// The requested host or target is unsupported.
    Unsupported(String),
}

impl From<io::Error> for ProjectError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) | Self::Unsupported(message) => f.write_str(message),
            Self::Io(error) => error.fmt(f),
            Self::Diagnostics(diagnostics) => {
                for diagnostic in diagnostics {
                    writeln!(
                        f,
                        "{}: {}",
                        diagnostic.source_path.as_deref().unwrap_or("build.ysa"),
                        diagnostic.message
                    )?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ProjectError {}
