//! デバッグ対象が受けたシグナルの報告と、再開時の受け渡し。

use super::Debugger;
use crate::registers;
use anyhow::{anyhow, bail, Result};
use nix::errno::Errno;
use nix::sys::signal::Signal;
use nix::sys::wait::{WaitPidFlag, WaitStatus};
use nix::unistd::Pid;
use rust_i18n::t;
use std::fs;

/// `nix` の `Signal` で表せる最大の番号。これより大きいものはリアルタイム
/// シグナル(glibc が `pthread_cancel` などで使うものを含む)。
const MAX_STANDARD_SIGNAL: i32 = 31;

/// 停止の原因になり、次に再開するときに対象へ渡すシグナル。
#[derive(Clone, Copy)]
pub(super) struct PendingSignal {
    number: i32,
    /// `signal <シグナル>` で指定されたもの。`handle` の設定によらず渡す。
    is_forced: bool,
}

/// シグナルを受けたときの動作 (`handle` コマンド)。
#[derive(Clone, Copy)]
pub(super) struct SignalPolicy {
    stop: bool,
    print: bool,
    pass: bool,
}

impl SignalPolicy {
    /// `SIGINT` は Ctrl-C による中断に使うため、GDB と同じく対象に渡さない。
    fn default_for(sig: Signal) -> Self {
        SignalPolicy {
            stop: true,
            print: true,
            pass: sig != Signal::SIGINT,
        }
    }
}

impl Debugger {
    /// `waitpid` と同じ。ただし `nix` は、リアルタイムシグナルによる停止を
    /// `EINVAL` にして情報を捨ててしまうため、番号を記録したうえで
    /// `WaitStatus::PtraceSyscall` として返す(`PTRACE_SYSCALL` は使わないので、
    /// 本来の意味では現れない)。
    pub(super) fn wait_status(
        &mut self,
        pid: Option<Pid>,
        flags: WaitPidFlag,
    ) -> nix::Result<WaitStatus> {
        let mut raw = 0;
        let target = pid.map_or(-1, Pid::as_raw);
        let result = unsafe { libc::waitpid(target, &mut raw, flags.bits()) };
        let tid = match Errno::result(result)? {
            0 => return Ok(WaitStatus::StillAlive),
            tid => Pid::from_raw(tid),
        };
        if libc::WIFSTOPPED(raw) && libc::WSTOPSIG(raw) > MAX_STANDARD_SIGNAL {
            let signal = PendingSignal {
                number: libc::WSTOPSIG(raw),
                is_forced: false,
            };
            self.pending_signals.insert(tid, signal);
            return Ok(WaitStatus::PtraceSyscall(tid));
        }
        WaitStatus::from_raw(tid, raw)
    }

    /// 停止中のスレッド `tid` を、1命令だけ (`step`) または次の停止まで
    /// 再開する。停止の原因になったシグナルがあれば、対象に渡す。
    pub(super) fn resume(&mut self, tid: Pid, step: bool) -> nix::Result<()> {
        if self.pending_initial_stop.contains(&tid) {
            self.settle_initial_stop(tid)?;
        }
        let request = if step {
            libc::PTRACE_SINGLESTEP
        } else {
            libc::PTRACE_CONT
        };
        let signal = self.signal_to_deliver(tid).unwrap_or(0);
        let result = unsafe { libc::ptrace(request, tid.as_raw(), 0, signal as libc::c_long) };
        Errno::result(result)?;
        self.pending_signals.remove(&tid);
        self.reported_stops.remove(&tid);
        Ok(())
    }

    /// `tid` を次に再開するときに渡すシグナルの番号。
    ///
    /// プロセスを止めるだけのシグナルを渡すと、全スレッドが改めて停止して
    /// しまうため、ハンドラがある場合だけ渡す。
    pub(super) fn signal_to_deliver(&self, tid: Pid) -> Option<i32> {
        let PendingSignal { number, is_forced } = *self.pending_signals.get(&tid)?;
        let Ok(sig) = Signal::try_from(number) else {
            return Some(number);
        };
        let is_delivered = is_forced
            || self.signal_policy(sig).pass
                && match sig {
                    Signal::SIGTSTP | Signal::SIGTTIN | Signal::SIGTTOU => has_handler(tid, sig),
                    _ => true,
                };
        is_delivered.then_some(number)
    }

    /// `tid` がシグナル `sig` で停止したことを記録する。渡すかどうかは再開時に
    /// 決めるので、停止した後の `handle` の変更も反映される。`SIGTRAP` と
    /// `SIGSTOP` はデバッガ自身が使うため、対象には渡さない。
    pub(super) fn record_signal(&mut self, tid: Pid, sig: Signal) {
        if !matches!(sig, Signal::SIGTRAP | Signal::SIGSTOP) {
            let signal = PendingSignal {
                number: sig as i32,
                is_forced: false,
            };
            self.pending_signals.insert(tid, signal);
        }
    }

    fn signal_policy(&self, sig: Signal) -> SignalPolicy {
        self.signal_policies
            .get(&sig)
            .copied()
            .unwrap_or_else(|| SignalPolicy::default_for(sig))
    }

    /// `sig` による停止を、報告せずに再開してよいか (`handle … nostop`)。
    pub(super) fn is_nostop_signal(&self, sig: Signal) -> bool {
        !self.signal_policy(sig).stop
    }

    /// `status` が `nostop` のシグナルによる停止なら、必要に応じて受けたことを
    /// 表示し、`true` を返す(呼び出し元は、対象をそのまま再開すること)。
    pub(super) fn take_nostop_signal(&mut self, status: WaitStatus) -> bool {
        let WaitStatus::Stopped(tid, sig) = status else {
            return false;
        };
        if !self.is_nostop_signal(sig) {
            return false;
        }
        if self.signal_policy(sig).print {
            println!("{}", t!("dbg.signal_received", sig = sig));
        }
        self.record_signal(tid, sig);
        true
    }

    /// 停止の原因になったシグナルの代わりに `name` のシグナルを渡して、実行を
    /// 再開する (`signal` コマンド)。`0` なら何も渡さない。
    pub fn cont_with_signal(&mut self, name: &str) -> Result<()> {
        let signal = match name {
            "0" => None,
            _ => Some(parse_signal(name)?),
        };
        let tid = self.pid()?;
        if Self::is_thread_running(tid) {
            bail!("{}", t!("dbg.signal_target_running"));
        }
        match signal {
            Some(sig) => {
                let signal = PendingSignal {
                    number: sig as i32,
                    is_forced: true,
                };
                self.pending_signals.insert(tid, signal);
            }
            None => {
                self.pending_signals.remove(&tid);
            }
        }
        self.cont()
    }

    /// シグナルを受けたときの動作を変え、変更後の設定を表示する
    /// (`handle` コマンド)。
    pub fn set_signal_policy(&mut self, name: &str, actions: &[&str]) -> Result<()> {
        let sig = parse_signal(name)?;
        if matches!(sig, Signal::SIGTRAP | Signal::SIGSTOP | Signal::SIGKILL) {
            bail!("{}", t!("dbg.signal_not_configurable", sig = sig));
        }
        let mut policy = self.signal_policy(sig);
        for &action in actions {
            match action {
                "stop" => (policy.stop, policy.print) = (true, true),
                "nostop" => policy.stop = false,
                "print" => policy.print = true,
                "noprint" => (policy.stop, policy.print) = (false, false),
                "pass" => policy.pass = true,
                "nopass" => policy.pass = false,
                _ => bail!("{}", t!("dbg.signal_bad_action", action = action)),
            }
        }
        // 止まらなくすると、実行中の対象を Ctrl-C で中断できなくなる。
        if sig == Signal::SIGINT && !policy.stop {
            bail!("{}", t!("dbg.signal_int_must_stop"));
        }
        self.signal_policies.insert(sig, policy);
        self.print_signal_policy(sig);
        Ok(())
    }

    /// シグナルを受けたときの動作を表示する (`info signals`)。
    pub fn list_signal_policies(&self, name: Option<&str>) -> Result<()> {
        if let Some(name) = name {
            self.print_signal_policy(parse_signal(name)?);
            return Ok(());
        }
        for sig in Signal::iterator() {
            if !matches!(sig, Signal::SIGTRAP | Signal::SIGSTOP | Signal::SIGKILL) {
                self.print_signal_policy(sig);
            }
        }
        Ok(())
    }

    fn print_signal_policy(&self, sig: Signal) {
        let answer = |value| match value {
            true => t!("dbg.signal_yes"),
            false => t!("dbg.signal_no"),
        };
        let policy = match sig {
            Signal::SIGTRAP | Signal::SIGSTOP => SignalPolicy {
                pass: false,
                ..SignalPolicy::default_for(sig)
            },
            _ => self.signal_policy(sig),
        };
        println!(
            "{}",
            t!(
                "dbg.signal_policy",
                sig = format!("{:<9}", sig.as_str()),
                stop = answer(policy.stop),
                print = answer(policy.print),
                pass = answer(policy.pass)
            )
        );
    }

    /// シグナルによる停止を報告する。`SIGINT` (Ctrl-C) による停止は、GDB 同様
    /// ユーザーが実行中のデバッグ対象を一時停止させて状況を見たいという意図が
    /// 明確なため、停止した PC のソース位置(無ければ逆アセンブル)も併せて
    /// 表示する。他のシグナル(クラッシュ系等)ではシグナル名のみを表示する。
    pub(super) fn report_signal_stop(&mut self, tid: Pid, sig: Signal) {
        self.record_signal(tid, sig);
        println!("{}", t!("dbg.stopped_signal", sig = sig));
        if sig == Signal::SIGINT {
            if let Ok(regs) = registers::get_regs(tid) {
                self.show_stop_location(regs.rip);
            }
        }
    }
}

/// `SIGUSR1`・`usr1`・`10` のような指定をシグナルとして解釈する。
fn parse_signal(text: &str) -> Result<Signal> {
    let upper = text.to_ascii_uppercase();
    let parsed = match upper.parse::<i32>() {
        Ok(number) => Signal::try_from(number),
        Err(_) if upper.starts_with("SIG") => upper.parse(),
        Err(_) => format!("SIG{upper}").parse(),
    };
    parsed.map_err(|_| anyhow!("{}", t!("dbg.signal_unknown", name = text)))
}

/// `tid` のプロセスが `sig` のハンドラを設定しているかどうか。
fn has_handler(tid: Pid, sig: Signal) -> bool {
    fs::read_to_string(format!("/proc/{}/status", tid.as_raw()))
        .ok()
        .and_then(|status| {
            let mask = status.lines().find_map(|l| l.strip_prefix("SigCgt:"))?;
            u64::from_str_radix(mask.trim(), 16).ok()
        })
        .is_some_and(|mask| mask & (1 << (sig as i32 - 1)) != 0)
}
