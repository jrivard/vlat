// vlat - A colorful, pretty and over-engineered yet easy to use ping monitoring utility.
// Copyright (C) 2026  Jason D. Rivard <code@jrivard.org>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Why a run couldn't start, or stopped with an error.

use std::io;

use crate::cli::ViewMode;
use crate::constants::MAX_TARGETS;
use crate::resolver::{DnsServerError, SpecError, TargetError};

/// Why vlat couldn't start, or stopped with an error.  The message is the
/// whole report; [`RunError::has_program_prefix`] says whether it is printed
/// after `vlat: `.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("error: {0}")]
    Spec(SpecError),
    /// A target that parses but can't be set up (no exec command, failed lookup).
    #[error(transparent)]
    Target(TargetError),
    #[error("error: {0} targets requested, vlat allows at most {MAX_TARGETS}\n  narrow the range/CIDR block or split targets across multiple runs")]
    TooManyTargets(usize),
    #[error("error: duplicate target '{0}' - use per-target overrides to probe the same host differently\n  e.g.  {0}:tcp:80 {0}:tcp:443")]
    DuplicateTarget(String),
    #[error("invalid bind address: '{0}'")]
    BindAddr(String),
    #[error("--dns-server '{server}': {error}")]
    DnsServer {
        server: String,
        error: DnsServerError,
    },
    /// ICMP is needed but unavailable: the explanation, already wrapped.
    #[error("{}", .0.join("\n"))]
    IcmpUnavailable(Vec<String>),
    #[error("cannot load system certificate store: {0}\n  To skip TLS certificate validation, use --tls-no-verify")]
    CertStoreUnreadable(String),
    #[error("system certificate store is empty\n  To skip TLS certificate validation, use --tls-no-verify")]
    CertStoreEmpty,
    #[error("{0}")]
    ElevatedExec(&'static str),
    #[error("terminal too small for {view} view\n  Current: {width}w × {height}h\n  Needed:  {min_width}w × {min_height}h")]
    TerminalTooSmall {
        view: ViewMode,
        width: u16,
        height: u16,
        min_width: u16,
        min_height: u16,
    },
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl RunError {
    /// Whether the report is printed after `vlat: `; the rest carry their own
    /// `error:` lead or are a block of explanation.
    pub fn has_program_prefix(&self) -> bool {
        !matches!(
            self,
            Self::TooManyTargets(_)
                | Self::DuplicateTarget(_)
                | Self::IcmpUnavailable(_)
                | Self::ElevatedExec(_)
        )
    }
}

impl From<SpecError> for RunError {
    fn from(e: SpecError) -> Self {
        Self::Spec(e)
    }
}

impl From<TargetError> for RunError {
    fn from(e: TargetError) -> Self {
        match e {
            TargetError::Spec(e) => Self::Spec(e),
            e => Self::Target(e),
        }
    }
}
