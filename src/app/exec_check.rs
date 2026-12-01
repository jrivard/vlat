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

//! Refusing to run exec probes as root.
//!
//! The check has to happen before any probe task exists: a task can launch its
//! command on another worker thread before the process exits.  `ProbeManager`
//! can't be created without an `ExecClearance`, and only `check_exec_privileges`
//! can make one, so skipping or reordering the check doesn't compile.

use crate::cli::{Args, PingMode};
use crate::resolver::parse_target_spec;

/// Proof that this run's exec targets, if any, are allowed to start.
#[derive(Debug, PartialEq)]
pub struct ExecClearance {
    /// Private, so this can't be constructed outside this module.
    needs_warning: bool,
}

impl ExecClearance {
    /// Exec targets are running as root (allowed by `--allow-elevated-exec`).
    pub fn needs_warning(&self) -> bool {
        self.needs_warning
    }
}

#[cfg(unix)]
pub fn is_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(unix))]
pub fn is_elevated() -> bool {
    false
}

/// Decide whether this run's exec targets may start, from the target specs
/// alone so it can be called before any probe exists.  `Err` is the message to
/// exit with.
pub fn check_exec_privileges(args: &Args, elevated: bool) -> Result<ExecClearance, &'static str> {
    // --demo ignores the target list and never runs commands.  A spec that
    // doesn't parse can't start a probe; target setup reports its error.
    let has_exec = !args.demo
        && args
            .targets
            .iter()
            .any(|spec| parse_target_spec(spec, args).is_ok_and(|p| p.mode == PingMode::Exec));
    let needs_warning = has_exec && elevated;
    if needs_warning && !args.allow_elevated_exec {
        return Err("error: exec probes cannot run as root.
       Shell commands from your config would execute with root privileges.
       Pass --allow-elevated-exec to override (a startup warning will be shown).");
    }
    Ok(ExecClearance { needs_warning })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(argv: &[&str], elevated: bool) -> Result<bool, &'static str> {
        let argv = std::iter::once(&"vlat").chain(argv);
        check_exec_privileges(&<Args as clap::Parser>::parse_from(argv), elevated)
            .map(|clearance| clearance.needs_warning())
    }

    #[test]
    fn root_is_refused_for_any_exec_target() {
        for argv in [
            &["box:exec,exec=true"][..],
            &["box:exec", "--exec-cmd", "true"],
            &["1.1.1.1", "box:exec,exec=true"],
            &["box", "--mode", "exec", "--exec-cmd", "true"],
            // A bad spec must not hide an exec target next to it.
            &["1.1.1.1,ip=bad", "box:exec,exec=true"],
        ] {
            let msg = check(argv, true).expect_err("must be refused");
            assert!(msg.contains("--allow-elevated-exec"), "{argv:?}: {msg}");
            assert!(!msg.contains("CAP_NET_RAW"), "only root is checked: {msg}");
        }
    }

    #[test]
    fn override_allows_root_with_a_warning() {
        let argv = ["box:exec,exec=true", "--allow-elevated-exec"];
        assert_eq!(check(&argv, true), Ok(true));
        assert_eq!(check(&argv, false), Ok(false), "no warning unless root");
    }

    #[test]
    fn unprivileged_non_exec_and_demo_runs_are_unaffected() {
        assert_eq!(check(&["box:exec,exec=true"], false), Ok(false));
        assert_eq!(check(&["1.1.1.1", "example.org:tcp:443"], true), Ok(false));
        assert_eq!(check(&["--demo"], true), Ok(false));
    }
}
