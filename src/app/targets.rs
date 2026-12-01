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

//! Per-target probe configuration, resolved once at startup from the target
//! spec's inline overrides and the global flags.  One `TargetConfig` per state
//! slot, at the same index as its `TargetState`.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use crate::cli::PingMode;

#[derive(Debug)]
pub struct TargetConfig {
    pub mode: PingMode,
    pub port: u16,
    /// Current address, shared with the probe task (updated on re-resolve).
    pub ip: Arc<Mutex<IpAddr>>,
    /// Hostname for DNS re-resolution and logging; None for IP literals.
    /// Exec targets carry their host label here so VLAT_HOST is set.
    pub hostname: Option<String>,
    pub interval: u64,
    pub timeout: f64,
    /// Seconds between DNS re-resolutions; 0 = never.
    pub resolve_interval: u64,
    /// (prefer_v4, prefer_v6) from the ip= override or the global -4/-6.
    pub ip_prefs: (bool, bool),
    pub http_path: Arc<String>,
    pub exec_cmd: Arc<String>,
}

impl TargetConfig {
    /// True when this target's address comes from DNS (and may be re-resolved).
    pub fn uses_dns(&self) -> bool {
        self.mode != PingMode::Exec && self.hostname.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(mode: PingMode, hostname: Option<&str>) -> TargetConfig {
        TargetConfig {
            mode,
            port: 0,
            ip: Arc::new(Mutex::new("0.0.0.0".parse().unwrap())),
            hostname: hostname.map(str::to_string),
            interval: 1000,
            timeout: 1.0,
            resolve_interval: 0,
            ip_prefs: (false, false),
            http_path: Arc::new(String::new()),
            exec_cmd: Arc::new(String::new()),
        }
    }

    #[test]
    fn only_non_exec_hostnames_use_dns() {
        assert!(cfg(PingMode::Icmp, Some("example.com")).uses_dns());
        assert!(!cfg(PingMode::Icmp, None).uses_dns(), "IP literal");
        assert!(
            !cfg(PingMode::Exec, Some("label")).uses_dns(),
            "exec host is just a label"
        );
    }
}
