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

//! Running probe tasks, and keeping their targets' addresses fresh.
//!
//! `ProbeManager` starts probe tasks and maps their messages back to target
//! slots.  `DnsRefresher` decides which hostnames are due another lookup.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use surge_ping::Client;
use tokio::sync::{mpsc, watch};
use tokio::time;

use super::exec_check::ExecClearance;
use super::targets::TargetConfig;
use crate::demo::DemoTarget;
use crate::probe::{
    spawn_demo_task, spawn_probe_task, DemoTask, IcmpDupTracker, ProbeTask, TlsConfig,
};
use crate::resolver::{fire_resolve, DnsResolver};
use crate::state::TargetState;
use crate::types::{ProbeResult, ProbeStarted, ResolveResult};

/// How often to retry a hostname that has never resolved.
const UNRESOLVED_RETRY_SECS: u64 = 5;

/// Longest gap between consecutive slots' first probes, so a few targets with
/// a long interval still start promptly.
const MAX_STAGGER: Duration = Duration::from_millis(100);

/// Settings and resources every probe task shares.
pub struct ProbeShared {
    pub icmp4: Option<Arc<Client>>,
    pub icmp6: Option<Arc<Client>>,
    pub bind_ip: Option<IpAddr>,
    pub dns_query: Arc<String>,
    pub tls_config: Arc<TlsConfig>,
    pub dup_tracker: Option<Arc<IcmpDupTracker>>,
    /// `--count`: probes to send per target.
    pub max_probes: Option<u64>,
    /// `--duration` deadline, also used by the main loop.
    pub stop_at: Option<time::Instant>,
    /// How many slots to spread the first probes over.
    pub target_count: usize,
}

pub struct ProbeManager {
    shared: ProbeShared,
    next_task_id: usize,
    /// Stable task id → target slot.
    task_slots: HashMap<usize, usize>,
    cancels: Vec<watch::Sender<bool>>,
    // Held so the receivers stay open when every task has finished: the main
    // loop treats a closed channel as a reason to quit.
    result_tx: mpsc::UnboundedSender<ProbeResult>,
    started_tx: mpsc::UnboundedSender<ProbeStarted>,
}

impl ProbeManager {
    /// Also returns the channels that probe results and probe starts arrive
    /// on.  Needs an `ExecClearance` so no probe can start before that check.
    pub fn new(
        _: &ExecClearance,
        shared: ProbeShared,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<ProbeResult>,
        mpsc::UnboundedReceiver<ProbeStarted>,
    ) {
        let (result_tx, result_rx) = mpsc::unbounded_channel();
        let (started_tx, started_rx) = mpsc::unbounded_channel();
        let manager = Self {
            shared,
            next_task_id: 0,
            task_slots: HashMap::new(),
            cancels: Vec::new(),
            result_tx,
            started_tx,
        };
        (manager, result_rx, started_rx)
    }

    pub fn stop_at(&self) -> Option<time::Instant> {
        self.shared.stop_at
    }

    /// The target slot a task probes; `None` if the task is unknown.
    pub fn slot_for(&self, task_id: usize) -> Option<usize> {
        self.task_slots.get(&task_id).copied()
    }

    /// Start probing `slot`, with its first probe after `start_delay`.
    pub fn start(&mut self, slot: usize, target: &TargetConfig, start_delay: Duration) {
        let (task_id, cancel) = self.register(slot);
        let shared = &self.shared;
        spawn_probe_task(ProbeTask {
            task_id,
            ip_shared: target.ip.clone(),
            interval: target.interval,
            timeout: target.timeout,
            mode: target.mode.clone(),
            port: target.port,
            icmp4: shared.icmp4.clone(),
            icmp6: shared.icmp6.clone(),
            bind_ip: shared.bind_ip,
            hostname: target.hostname.clone().map(Arc::new),
            dns_query: shared.dns_query.clone(),
            tls_config: shared.tls_config.clone(),
            http_path: target.http_path.clone(),
            exec_cmd: target.exec_cmd.clone(),
            tx: self.result_tx.clone(),
            start_tx: self.started_tx.clone(),
            cancel,
            start_delay,
            dup_tracker: shared.dup_tracker.clone(),
            max_probes: shared.max_probes,
            stop_at: shared.stop_at,
        });
    }

    /// `start`, delayed by the slot's place in the stagger.
    pub fn start_staggered(&mut self, slot: usize, target: &TargetConfig) {
        self.start(slot, target, self.stagger(slot, target.interval));
    }

    /// Start the probes that startup chose (see `Startup::first_probes`).
    pub fn start_first(&mut self, first: Vec<FirstProbe>, targets: &[TargetConfig]) {
        for probe in first {
            match probe {
                FirstProbe::Now(slot) => self.start(slot, &targets[slot], Duration::ZERO),
                FirstProbe::Staggered(slot) => self.start_staggered(slot, &targets[slot]),
                FirstProbe::Demo {
                    slot,
                    demo,
                    interval,
                } => self.start_demo(slot, demo, interval),
            }
        }
    }

    /// Start a synthetic target.  It sends the same messages a real probe
    /// would, so nothing downstream needs to know the data isn't real.
    pub fn start_demo(&mut self, slot: usize, demo: DemoTarget, interval: u64) {
        let (task_id, cancel) = self.register(slot);
        spawn_demo_task(DemoTask {
            task_id,
            profile: demo.profile,
            script: demo.script,
            interval,
            tx: self.result_tx.clone(),
            start_tx: self.started_tx.clone(),
            cancel,
            start_delay: self.stagger(slot, interval),
            max_probes: self.shared.max_probes,
            stop_at: self.shared.stop_at,
        });
    }

    /// Cancel every task.
    pub fn stop(&self) {
        for cancel in &self.cancels {
            let _ = cancel.send(true);
        }
    }

    /// How long `slot` waits before its first probe.  Targets with the same
    /// `interval` (in ms) are spread out over it, up to `MAX_STAGGER` apart,
    /// and stay that far apart because each repeats at that interval.
    fn stagger(&self, slot: usize, interval: u64) -> Duration {
        let slots = self.shared.target_count.max(1) as u32;
        let gap = Duration::from_millis(interval) / slots;
        gap.min(MAX_STAGGER) * slot as u32
    }

    /// Allocate a task id for `slot`, and the channel that cancels it.
    fn register(&mut self, slot: usize) -> (usize, watch::Receiver<bool>) {
        let task_id = self.next_task_id;
        self.next_task_id += 1;
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.task_slots.insert(task_id, slot);
        self.cancels.push(cancel_tx);
        (task_id, cancel_rx)
    }
}

/// A probe task for startup to start (see `Startup::first_probes`).
pub enum FirstProbe {
    /// Probe the target in this slot straight away.
    Now(usize),
    /// Probe it after its slot's stagger delay.
    Staggered(usize),
    /// Run the synthetic target in this slot.
    Demo {
        slot: usize,
        demo: DemoTarget,
        interval: u64,
    },
}

/// Slots that can share one DNS lookup.
#[derive(Debug, PartialEq)]
pub struct HostGroup {
    pub host: String,
    /// (prefer_v4, prefer_v6).  Part of the grouping, so ip=4 and ip=6 copies
    /// of the same name each get their own address.
    pub ip_prefs: (bool, bool),
    pub slots: Vec<usize>,
}

/// Group the DNS-based targets that pass `include` by hostname and address
/// family, in no particular order.
pub fn group_by_host(
    targets: &[TargetConfig],
    include: impl Fn(&TargetConfig) -> bool,
) -> Vec<HostGroup> {
    let mut groups: HashMap<(&String, (bool, bool)), Vec<usize>> = HashMap::new();
    for (slot, target) in targets.iter().enumerate() {
        if !target.uses_dns() || !include(target) {
            continue;
        }
        if let Some(host) = &target.hostname {
            groups
                .entry((host, target.ip_prefs))
                .or_default()
                .push(slot);
        }
    }
    groups
        .into_iter()
        .map(|((host, ip_prefs), slots)| HostGroup {
            host: host.clone(),
            ip_prefs,
            slots,
        })
        .collect()
}

/// Periodic DNS re-resolution.
pub struct DnsRefresher {
    resolver: Option<DnsResolver>,
    // Also keeps the receiver open between lookups; once closed, it would be
    // permanently ready and spin the main loop.
    result_tx: mpsc::UnboundedSender<ResolveResult>,
    /// Per slot: when its last lookup started.
    last: Vec<Instant>,
    /// Per slot: its initial lookup failed and none has succeeded since.
    never_resolved: Vec<bool>,
    /// Per slot: its initial lookup hasn't finished yet.
    first_lookup_pending: Vec<bool>,
}

impl DnsRefresher {
    /// Intervals count from `now`, so call this once targets are set up.  Also
    /// returns the channel lookup results arrive on.
    pub fn new(
        n_targets: usize,
        resolver: Option<DnsResolver>,
        now: Instant,
    ) -> (Self, mpsc::UnboundedReceiver<ResolveResult>) {
        let (result_tx, result_rx) = mpsc::unbounded_channel();
        let refresher = Self {
            resolver,
            result_tx,
            last: vec![now; n_targets],
            never_resolved: vec![false; n_targets],
            first_lookup_pending: vec![false; n_targets],
        };
        (refresher, result_rx)
    }

    /// Per slot: whether it's still waiting for its first address, after its
    /// initial lookup failed.  Such a slot has no probe task.
    pub fn never_resolved(&self) -> &[bool] {
        &self.never_resolved
    }

    pub fn set_never_resolved(&mut self, slot: usize, never_resolved: bool) {
        self.never_resolved[slot] = never_resolved;
    }

    /// Record whether `slot`'s initial lookup is still running.  Until it
    /// finishes, the slot is never looked up again, even when forced: the
    /// initial lookup starts the slot's probe task, and so would a repeat
    /// lookup that finished first, giving it two.
    pub fn set_first_lookup_pending(&mut self, slot: usize, pending: bool) {
        self.first_lookup_pending[slot] = pending;
    }

    /// Start a lookup for every hostname that's due, or for all of them when
    /// `force`.  Targets that never re-resolve, or whose initial lookup is
    /// still running, are always left out.
    /// Look up the hostnames that are due (all of them with `force`).
    /// Returns how many it's looking up.
    pub fn refresh(
        &mut self,
        force: bool,
        targets: &[TargetConfig],
        states: &mut [TargetState],
    ) -> usize {
        let due = self.take_due(force, targets, states, Instant::now());
        let n = due.len();
        for group in due {
            let (prefer_v4, prefer_v6) = group.ip_prefs;
            fire_resolve(
                group.slots,
                group.host,
                prefer_v4,
                prefer_v6,
                self.result_tx.clone(),
                self.resolver.clone(),
            );
        }
        n
    }

    /// The groups to look up now, with their slots marked as resolving.
    fn take_due(
        &mut self,
        force: bool,
        targets: &[TargetConfig],
        states: &mut [TargetState],
        now: Instant,
    ) -> Vec<HostGroup> {
        let mut groups = group_by_host(targets, |t| t.resolve_interval != 0);
        // One due slot is enough: the whole group shares its lookup.
        groups.retain(|group| {
            if group
                .slots
                .iter()
                .any(|&slot| self.first_lookup_pending[slot])
            {
                return false;
            }
            force
                || group.slots.iter().any(|&slot| {
                    let interval = if self.never_resolved[slot] {
                        UNRESOLVED_RETRY_SECS
                    } else {
                        targets[slot].resolve_interval
                    };
                    !states[slot].resolving
                        && now.duration_since(self.last[slot]).as_secs() >= interval
                })
        });
        for &slot in groups.iter().flat_map(|group| &group.slots) {
            self.last[slot] = now;
            states[slot].resolving = true;
            states[slot].resolve_error = None;
        }
        groups
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app::exec_check::check_exec_privileges;
    use crate::cli::{Args, PingMode};
    use crate::probe::{TlsVerify, TlsVersion};
    use std::sync::Mutex;

    const V4: (bool, bool) = (true, false);
    const V6: (bool, bool) = (false, true);

    pub fn target(hostname: Option<&str>, resolve_interval: u64) -> TargetConfig {
        TargetConfig {
            mode: PingMode::Tcp,
            port: 1,
            ip: Arc::new(Mutex::new("127.0.0.1".parse().unwrap())),
            hostname: hostname.map(str::to_string),
            interval: 1000,
            timeout: 1.0,
            resolve_interval,
            ip_prefs: V4,
            http_path: Arc::new(String::new()),
            exec_cmd: Arc::new(String::new()),
        }
    }

    fn states(n: usize) -> Vec<TargetState> {
        (0..n).map(|_| TargetState::new("t".to_string())).collect()
    }

    pub fn manager(
        target_count: usize,
    ) -> (
        ProbeManager,
        mpsc::UnboundedReceiver<ProbeResult>,
        mpsc::UnboundedReceiver<ProbeStarted>,
    ) {
        let args = <Args as clap::Parser>::parse_from(["vlat", "127.0.0.1"]);
        let clearance = check_exec_privileges(&args, false).unwrap();
        ProbeManager::new(
            &clearance,
            ProbeShared {
                icmp4: None,
                icmp6: None,
                bind_ip: None,
                dns_query: Arc::new(String::new()),
                tls_config: Arc::new(TlsConfig {
                    verify: TlsVerify::Skip,
                    version: TlsVersion::Any,
                }),
                dup_tracker: None,
                max_probes: None,
                stop_at: None,
                target_count,
            },
        )
    }

    /// Slots of each due group, sorted (groups come in no particular order).
    fn due(
        dns: &mut DnsRefresher,
        force: bool,
        targets: &[TargetConfig],
        states: &mut [TargetState],
        now: Instant,
    ) -> Vec<Vec<usize>> {
        let mut slots: Vec<_> = dns
            .take_due(force, targets, states, now)
            .into_iter()
            .map(|g| g.slots)
            .collect();
        slots.sort();
        slots
    }

    #[tokio::test]
    async fn task_ids_map_to_their_slots_even_out_of_order() {
        let (mut probes, _results, _started) = manager(1);
        let later = Duration::from_secs(3600);
        for slot in [2, 0, 1] {
            probes.start(slot, &target(None, 0), later);
        }
        let slots: Vec<_> = (0..4).map(|id| probes.slot_for(id)).collect();
        assert_eq!(slots, [Some(2), Some(0), Some(1), None]);
    }

    #[tokio::test]
    async fn stopping_ends_every_task_and_closes_the_channels() {
        let (mut probes, mut results, mut started) = manager(1);
        let later = Duration::from_secs(3600);
        for slot in 0..3 {
            probes.start(slot, &target(None, 0), later);
        }
        probes.stop();
        // With the manager gone, the channels close once every task has exited.
        drop(probes);
        let closed = async { results.recv().await.is_none() && started.recv().await.is_none() };
        assert!(time::timeout(Duration::from_secs(5), closed).await.unwrap());
    }

    #[tokio::test]
    async fn channels_stay_open_with_no_tasks_running() {
        let (_probes, mut results, mut started) = manager(1);
        let (_dns, mut resolved) = DnsRefresher::new(0, None, Instant::now());
        use mpsc::error::TryRecvError::Empty;
        assert_eq!(results.try_recv().err(), Some(Empty));
        assert_eq!(started.try_recv().err(), Some(Empty));
        assert_eq!(resolved.try_recv().err(), Some(Empty));
    }

    #[test]
    fn stagger_spreads_slots_over_their_interval() {
        let delay = |target_count, slot, interval| {
            let (probes, _results, _started) = manager(target_count);
            probes.stagger(slot, interval)
        };
        let ms = Duration::from_millis;
        assert_eq!(delay(1, 0, 1000), ms(0));
        assert_eq!(delay(50, 49, 1000), ms(980));
        assert_eq!(delay(4, 3, 1000), ms(300), "at most 100 ms apart");
        assert_eq!(delay(10, 9, 100), ms(90), "the target's own interval");
        assert_eq!(delay(400, 399, 200), Duration::from_micros(199_500));
    }

    #[test]
    fn groups_share_a_lookup_per_hostname_and_family() {
        let mut targets = vec![
            target(Some("a.example"), 60),
            target(Some("b.example"), 60),
            target(Some("a.example"), 60),
            target(Some("a.example"), 60),
            target(None, 60),
            target(Some("label"), 60),
        ];
        targets[3].ip_prefs = V6;
        targets[5].mode = PingMode::Exec; // not a real hostname
        let mut groups = group_by_host(&targets, |_| true);
        groups.sort_by(|a, b| a.slots.cmp(&b.slots));
        let group = |host: &str, ip_prefs, slots: &[usize]| HostGroup {
            host: host.to_string(),
            ip_prefs,
            slots: slots.to_vec(),
        };
        assert_eq!(
            groups,
            [
                group("a.example", V4, &[0, 2]),
                group("b.example", V4, &[1]),
                group("a.example", V6, &[3]),
            ]
        );
    }

    #[test]
    fn lookups_wait_for_the_interval_then_restart_it() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let targets = [target(Some("a"), 60), target(Some("b"), 30)];
        let mut states = states(2);
        states[1].resolve_error = Some("old".to_string());
        let (mut dns, _rx) = DnsRefresher::new(2, None, start);

        assert!(due(&mut dns, false, &targets, &mut states, at(29)).is_empty());
        assert_eq!(
            due(&mut dns, false, &targets, &mut states, at(30)),
            [vec![1]]
        );
        assert!(states[1].resolving && !states[0].resolving);
        assert_eq!(states[1].resolve_error, None);

        states[1].resolving = false;
        assert!(due(&mut dns, false, &targets, &mut states, at(59)).is_empty());
        assert_eq!(
            due(&mut dns, false, &targets, &mut states, at(60)),
            [vec![0], vec![1]]
        );
    }

    #[test]
    fn one_due_slot_refreshes_its_whole_group() {
        let start = Instant::now();
        let targets = [target(Some("a"), 600), target(Some("a"), 10)];
        let mut states = states(2);
        let (mut dns, _rx) = DnsRefresher::new(2, None, start);
        let now = start + Duration::from_secs(10);
        assert_eq!(
            due(&mut dns, false, &targets, &mut states, now),
            [vec![0, 1]]
        );
        assert!(states.iter().all(|s| s.resolving));
        assert_eq!(dns.last, [now, now]);
    }

    #[test]
    fn never_resolved_slots_retry_sooner_until_they_resolve() {
        let start = Instant::now();
        let now = start + Duration::from_secs(UNRESOLVED_RETRY_SECS);
        let targets = [target(Some("a"), 600)];
        let mut states = states(1);
        let (mut dns, _rx) = DnsRefresher::new(1, None, start);
        assert!(due(&mut dns, false, &targets, &mut states, now).is_empty());

        dns.set_never_resolved(0, true);
        assert_eq!(dns.never_resolved(), [true]);
        let early = now - Duration::from_secs(1);
        assert!(due(&mut dns, false, &targets, &mut states, early).is_empty());
        assert_eq!(due(&mut dns, false, &targets, &mut states, now), [vec![0]]);

        states[0].resolving = false;
        dns.set_never_resolved(0, false);
        let later = now + Duration::from_secs(UNRESOLVED_RETRY_SECS);
        assert!(due(&mut dns, false, &targets, &mut states, later).is_empty());
    }

    #[test]
    fn force_skips_the_wait_but_not_targets_that_never_refresh() {
        let now = Instant::now();
        let targets = [
            target(Some("a"), 600),
            target(Some("b"), 0),
            target(None, 600),
        ];
        let mut states = states(3);
        let (mut dns, _rx) = DnsRefresher::new(3, None, now);
        // A lookup already in flight only holds back unforced refreshes.
        states[0].resolving = true;
        let later = now + Duration::from_secs(6000);
        assert!(due(&mut dns, false, &targets, &mut states, later).is_empty());
        assert_eq!(due(&mut dns, true, &targets, &mut states, now), [vec![0]]);
    }

    #[test]
    fn an_initial_lookup_in_flight_is_never_repeated_even_when_forced() {
        let now = Instant::now();
        let targets = [target(Some("a"), 600), target(Some("b"), 600)];
        let mut states = states(2);
        let (mut dns, _rx) = DnsRefresher::new(2, None, now);
        dns.set_first_lookup_pending(0, true);
        states[0].resolving = true;
        let later = now + Duration::from_secs(6000);
        assert_eq!(due(&mut dns, true, &targets, &mut states, now), [vec![1]]);
        states[1].resolving = false;
        assert_eq!(
            due(&mut dns, false, &targets, &mut states, later),
            [vec![1]]
        );

        dns.set_first_lookup_pending(0, false);
        assert_eq!(
            due(&mut dns, true, &targets, &mut states, later),
            [vec![0], vec![1]]
        );
    }
}
