//! デバッグ対象が受けたシグナルの報告と、再開時の受け渡し。

use super::Debugger;
use crate::registers;
use nix::errno::Errno;
use nix::sys::signal::Signal;
use nix::sys::wait::{WaitPidFlag, WaitStatus};
use nix::unistd::Pid;
use rust_i18n::t;
use std::fs;

/// `nix` の `Signal` で表せる最大の番号。これより大きいものはリアルタイム
/// シグナル(glibc が `pthread_cancel` などで使うものを含む)。
const MAX_STANDARD_SIGNAL: i32 = 31;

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
            self.pending_signals.insert(tid, libc::WSTOPSIG(raw));
            return Ok(WaitStatus::PtraceSyscall(tid));
        }
        WaitStatus::from_raw(tid, raw)
    }

    /// 停止中のスレッド `tid` を、1命令だけ (`step`) または次の停止まで
    /// 再開する。停止の原因になったシグナルがあれば、対象に渡す。
    pub(super) fn resume(&mut self, tid: Pid, step: bool) -> nix::Result<()> {
        let request = if step {
            libc::PTRACE_SINGLESTEP
        } else {
            libc::PTRACE_CONT
        };
        let signal = self.pending_signals.get(&tid).copied().unwrap_or(0);
        let result = unsafe { libc::ptrace(request, tid.as_raw(), 0, signal as libc::c_long) };
        Errno::result(result)?;
        self.pending_signals.remove(&tid);
        Ok(())
    }

    /// `tid` がシグナル `sig` で停止したことを記録し、次に再開するときに渡す。
    ///
    /// GDB と同じく、デバッガの操作に使う `SIGINT` と `SIGTRAP` は渡さない。
    /// プロセスを止めるだけのシグナルを渡すと、全スレッドが改めて停止して
    /// しまうため、ハンドラがある場合だけ渡す。
    pub(super) fn record_signal(&mut self, tid: Pid, sig: Signal) {
        let is_delivered = match sig {
            Signal::SIGINT | Signal::SIGTRAP | Signal::SIGSTOP => false,
            Signal::SIGTSTP | Signal::SIGTTIN | Signal::SIGTTOU => has_handler(tid, sig),
            _ => true,
        };
        if is_delivered {
            self.pending_signals.insert(tid, sig as i32);
        }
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
