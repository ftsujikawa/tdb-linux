use super::{Debugger, PendingBreak, DEBUGGEE_PID};
use crate::registers;
use anyhow::{anyhow, bail, Context, Result};
use nix::errno::Errno;
use nix::sys::personality::{self, Persona};
use nix::sys::ptrace;
use nix::sys::ptrace::Options;
use nix::sys::signal::Signal;
use nix::sys::wait::{waitid, waitpid, Id, WaitPidFlag, WaitStatus};
use nix::unistd::{execv, fork, ForkResult, Pid};
use rust_i18n::t;
use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl Debugger {
    /// 現在フォーカスしているスレッドの tid を返す(`current_tid`)。
    /// レジスタ/メモリ/ブレークポイント等、ptrace で特定のスレッドを
    /// 指定する必要がある操作はすべてこれを経由する。マルチスレッドの
    /// デバッグ対象では、ブレークポイント/ウォッチポイントのヒットに
    /// 応じてこれが自動的に切り替わる(`thread <n>` でも手動切り替え可能)。
    /// メソッド名は歴史的経緯で `pid` のままだが、実質的には「現在の
    /// スレッドの tid」を返す。
    pub(super) fn pid(&self) -> Result<Pid> {
        self.current_tid
            .ok_or_else(|| anyhow!("{}", t!("dbg.not_running")))
    }

    /// `thread`/`lock` コマンドの引数を tid に解決する。`info threads` の
    /// 先頭列(デバッガが振った小さい番号)を主な入力として想定するが、
    /// 括弧内に表示される実際の OS の tid(pid)をそのまま渡された場合も
    /// 受け付ける(ユーザーが `info threads` の表示のどちらを指しているか
    /// 迷わずに済むようにするための救済措置)。
    fn resolve_thread_id(&self, id: u32) -> Option<Pid> {
        if let Some(&tid) = self.thread_ids.get(&id) {
            return Some(tid);
        }
        self.threads
            .iter()
            .find(|&&tid| tid.as_raw() == id as i32)
            .copied()
    }

    /// メッセージ表示用に、`tid` に対応するデバッガの小さい番号を返す
    /// (`resolve_thread_id` で生の OS tid を受け付けた場合、ユーザーが
    /// 入力した値をそのまま「id」として表示すると `info threads` の id 列と
    /// 食い違って紛らわしいため、常に正規の番号に揃える)。見つからなければ
    /// `fallback`(ユーザーの入力値)をそのまま返す。
    fn canonical_thread_id(&self, tid: Pid, fallback: u32) -> u32 {
        self.thread_ids
            .iter()
            .find(|(_, &v)| v == tid)
            .map(|(&k, _)| k)
            .unwrap_or(fallback)
    }

    /// `thread apply all <コマンド>` 用に、既知の全スレッド(`fork(2)` 由来の
    /// 別プロセスのスレッドも含む)の番号を昇順で返す。
    pub fn thread_ids_sorted(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.thread_ids.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// `thread apply all` の実行中、対象スレッドへ一時的にフォーカスを
    /// 移す。`switch_thread` と違い `lock` 中の制限を無視する(呼び出し側が
    /// 必ず `restore_focus` で元に戻す前提の内部専用 API)。
    pub fn focus_thread_for_apply(&mut self, id: u32) -> Result<()> {
        let tid = self
            .resolve_thread_id(id)
            .ok_or_else(|| anyhow!("{}", t!("dbg.thread_not_found", id = id)))?;
        self.fixup_breakpoint_rip(tid)
            .map_err(|_| anyhow!("{}", t!("dbg.thread_not_stopped", id = id)))?;
        self.current_tid = Some(tid);
        Ok(())
    }

    /// 現在のフォーカスを返す(`thread apply all` 実行前の状態を保存するため)。
    pub fn current_focus(&self) -> Option<Pid> {
        self.current_tid
    }

    /// フォーカスを復元する(`thread apply all` 実行後、元のスレッドへ戻すため)。
    pub fn restore_focus(&mut self, tid: Option<Pid>) {
        self.current_tid = tid;
    }

    /// デバッグ対象の終了を記録する。SIGINT 転送スレッドが古い(既に
    /// 終了した)pid に送らないよう、`DEBUGGEE_PID` も併せてクリアする。
    pub(super) fn mark_exited(&mut self) {
        self.exited = true;
        DEBUGGEE_PID.store(0, Ordering::SeqCst);
    }

    /// `step`/`next` など、フォーカス中のスレッドだけを待つ経路で `tid` の
    /// 終了を検出した際の後始末。`mark_exited` に加え、終了したスレッドを
    /// 記録から取り除く。残しておくと、以後のコマンドが「実行されていない」
    /// ではなく、存在しない tid への ptrace 失敗 (`ESRCH`) を報告してしまう。
    pub(super) fn mark_thread_exited(&mut self, tid: Pid) {
        self.on_thread_gone(tid);
        self.mark_exited();
    }

    /// 新規スレッド `tid` を登録する(`PTRACE_O_TRACECLONE` による自動
    /// アタッチ検出時、`wait_and_report` から呼ぶ)。この時点ではまだ停止して
    /// いないことがあるため、ウォッチポイントの設定は、初回停止を確認して
    /// から `sync_watchpoints` で行う。
    pub(super) fn register_thread(&mut self, tid: Pid) {
        if self.threads.insert(tid) {
            let id = self.next_thread_id;
            self.next_thread_id += 1;
            self.thread_ids.insert(id, tid);
            self.pending_initial_stop.insert(tid);
        }
    }

    /// 停止中のスレッド `tid` のデバッグレジスタを、現在のウォッチポイントに
    /// 合わせる(DR レジスタはスレッドごとの状態で、新しいスレッドには
    /// 引き継がれない)。使っていない枠は無効にする。
    pub(super) fn sync_watchpoints(&self, tid: Pid) -> Result<()> {
        for (slot, wp) in self.watchpoints.iter().enumerate() {
            match wp {
                Some(wp) => self.install_watch_slot(tid, slot, wp.addr, wp.len)?,
                None => self.uninstall_watch_slot(tid, slot)?,
            }
        }
        Ok(())
    }

    /// フォーカス中以外の全スレッドに、現在のウォッチポイントを反映する。
    /// 動作中のスレッドは一瞬だけ止める。
    pub(super) fn sync_watchpoints_in_other_threads(&mut self) {
        for tid in self.threads.iter().copied().collect::<Vec<_>>() {
            // 初回停止がまだのスレッドには、それを受け取ったときに反映する。
            if Some(tid) != self.current_tid
                && !self.pending_initial_stop.contains(&tid)
                && !self.replaced_threads.contains(&tid)
            {
                self.with_thread_paused(tid, |dbg| {
                    let _ = dbg.sync_watchpoints(tid);
                });
            }
        }
    }

    /// `tid` を ptrace 停止させた状態で `action` を行う。既に停止していれば
    /// そのまま行い、動作中なら `SIGSTOP` で止めて、終わったら再開する。
    ///
    /// 止める前にブレークポイントなど別の理由で停止した場合、その停止は
    /// 消費せず (`WNOWAIT`)、後で `wait_and_report` が通常どおり報告する。
    /// 遅れて届く `SIGSTOP` は `pending_pause_stop` で読み飛ばす。終了した
    /// スレッドや、時間内に止まらないスレッドでは `action` を行わない。
    /// `action` を行ったかどうかを返す。
    fn with_thread_paused(&mut self, tid: Pid, action: impl Fn(&Self)) -> bool {
        const TIMEOUT: Duration = Duration::from_secs(1);
        if registers::read_dr(tid, 7).is_ok() {
            action(self);
            return true;
        }
        // 終了処理中のスレッド(他のスレッドを待っているメインスレッドなど)は
        // 止まらない。
        if !Self::is_thread_running(tid) {
            return false;
        }
        // スレッド宛てに送る。追跡中の tid は tdb が回収するまで再利用されない。
        if unsafe { libc::syscall(libc::SYS_tkill, tid.as_raw(), libc::SIGSTOP) } != 0 {
            return false;
        }
        self.pending_pause_stop.insert(tid);
        let peek = WaitPidFlag::WEXITED
            | WaitPidFlag::WSTOPPED
            | WaitPidFlag::WNOHANG
            | WaitPidFlag::WNOWAIT
            | WaitPidFlag::__WALL;
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            match waitid(Id::Pid(tid), peek) {
                Ok(WaitStatus::StillAlive) => {
                    if !Self::is_thread_running(tid) && registers::read_dr(tid, 7).is_err() {
                        return false;
                    }
                    std::thread::sleep(Duration::from_micros(100));
                }
                // `waitid` は ptrace による停止を `Stopped` ではなく
                // `PtraceEvent`(イベント番号0)として返す。
                Ok(
                    WaitStatus::Stopped(_, Signal::SIGSTOP)
                    | WaitStatus::PtraceEvent(_, Signal::SIGSTOP, 0),
                ) => {
                    let _ = self.wait_status(Some(tid), WaitPidFlag::__WALL);
                    self.pending_pause_stop.remove(&tid);
                    if self.pending_initial_stop.remove(&tid) {
                        // 自動アタッチ直後の初回停止を兼ねていた。
                        self.prepare_new_thread(tid);
                    }
                    action(self);
                    self.resume_or_hold(tid);
                    return true;
                }
                // リアルタイムシグナルによる停止は、`nix` では表せない。
                Err(Errno::EINVAL) => {
                    action(self);
                    return true;
                }
                Ok(WaitStatus::Exited(..) | WaitStatus::Signaled(..)) | Err(_) => return false,
                Ok(_) => {
                    action(self);
                    return true;
                }
            }
        }
        false
    }

    /// 初回停止中の新しいスレッド/プロセス `tid` に、現在のウォッチポイントを
    /// 設定する。別プロセスなら、`fork` と前後して設定されたブレークポイントも
    /// そのメモリに反映する。
    pub(super) fn prepare_new_thread(&self, tid: Pid) {
        let _ = self.sync_watchpoints(tid);
        if Self::process_of(tid) == Some(tid) && !self.replaced_threads.contains(&tid) {
            for (&addr, bp) in &self.breakpoints {
                if bp.enabled && !self.is_temporary_breakpoint(addr) {
                    let _ = bp.install_in(tid);
                }
            }
        }
    }

    /// `tid` の自動アタッチ直後の初回停止が、まだ受け取られていなければ、
    /// ここで受け取る(`pending_initial_stop` を消す)。
    ///
    /// 初回停止を受け取らずに再開すると、その停止は再開で消費されるが
    /// `pending_initial_stop` には残る。後で届く本当のブレークポイントの停止を
    /// 初回停止と取り違えて読み飛ばし、`rip` を戻さずに再開して SIGSEGV に
    /// なる。初回停止が 1 秒以内に届かなければ、再開せずにエラーを返す。
    pub(super) fn settle_initial_stop(&mut self, tid: Pid) -> nix::Result<()> {
        const TIMEOUT: Duration = Duration::from_secs(1);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.wait_status(Some(tid), WaitPidFlag::WNOHANG | WaitPidFlag::__WALL) {
                Ok(WaitStatus::StillAlive) => {
                    if Instant::now() >= deadline {
                        return Err(Errno::ETIMEDOUT);
                    }
                    std::thread::sleep(Duration::from_micros(50));
                }
                Ok(_) | Err(Errno::ECHILD) => break,
                Err(err) => return Err(err),
            }
        }
        self.pending_initial_stop.remove(&tid);
        self.prepare_new_thread(tid);
        Ok(())
    }

    /// フォーカス中のものとは別のメモリを持つプロセス(`fork` の親子)の
    /// それぞれについて、スレッドを1つ選び、停止させた状態で `action` を行う。
    /// 終了済みのメインスレッドなどでは行えないため、同じプロセスの別の
    /// スレッドを順に試す。
    pub(super) fn for_each_other_process(&mut self, action: impl Fn(&Self, Pid)) {
        let mut done: HashSet<Pid> = self
            .current_tid
            .and_then(Self::process_of)
            .into_iter()
            .collect();
        for tid in self.threads.iter().copied().collect::<Vec<_>>() {
            let Some(process) = Self::process_of(tid) else {
                continue;
            };
            if self.replaced_threads.contains(&tid) {
                continue;
            }
            if !done.contains(&process) && self.with_thread_paused(tid, |dbg| action(dbg, tid)) {
                done.insert(process);
            }
        }
    }

    /// スレッド `tid` が属するプロセス(スレッドグループ)の pid。
    fn process_of(tid: Pid) -> Option<Pid> {
        let status = fs::read_to_string(format!("/proc/{}/status", tid.as_raw())).ok()?;
        let id = status.lines().find_map(|line| line.strip_prefix("Tgid:"))?;
        id.trim().parse().ok().map(Pid::from_raw)
    }

    /// `tid` を1命令だけ (`step`) または次の停止まで進めて待つ。
    /// `with_thread_paused` の `SIGSTOP` が遅れて届いた場合は、読み飛ばして
    /// やり直す(シグナルは命令を実行する前に届く)。
    pub(super) fn resume_and_wait(&mut self, tid: Pid, step: bool) -> Result<WaitStatus> {
        self.silent_signal_origin = None;
        loop {
            self.resume(tid, step)?;
            let status = self.wait_for_thread(tid)?;
            if let Some(exec_tid) = exec_event_tid(&status) {
                self.on_exec(exec_tid);
                return Ok(status);
            }
            if !self.is_internal_stop(status) {
                return Ok(status);
            }
            if step && self.signal_to_deliver(tid).is_some() {
                let regs = registers::get_regs(tid)?;
                self.silent_signal_origin = Some((regs.rip, regs.rsp));
            }
        }
    }

    /// `status` が、報告せずにそのまま再開すべき停止かどうか。必要な処理は
    /// ここで済ませる。`nostop` のシグナルとリアルタイムシグナルは、停止を
    /// 報告せずに対象へ渡す。
    fn is_internal_stop(&mut self, status: WaitStatus) -> bool {
        matches!(status, WaitStatus::PtraceSyscall(_))
            || self.take_pause_stop(status)
            || self.adopt_new_thread(status)
            || self.take_nostop_signal(status)
    }

    /// `tid` を次の停止まで進めて待つ。`resume_and_wait` と違い、長く待つ間に
    /// 別のスレッドがブレークポイントなどで停止したら、それを報告して `None` を
    /// 返す(`tid` は動いたままになる)。`tid` が `pthread_join` などで、その
    /// スレッドを待っていることがあるため。
    pub(super) fn resume_until_stop(&mut self, tid: Pid) -> Result<Option<WaitStatus>> {
        loop {
            self.resume(tid, false)?;
            let Some(status) = self.wait_for_thread_or_other_stop(tid, true)? else {
                return Ok(None);
            };
            if let Some(exec_tid) = exec_event_tid(&status) {
                self.on_exec(exec_tid);
                return Ok(Some(status));
            }
            if !self.is_internal_stop(status) {
                return Ok(Some(status));
            }
        }
    }

    /// `status` が新しいスレッド/プロセスの作成を知らせる停止なら、それを登録
    /// して動かし、`true` を返す(呼び出し元は、作成した側を再開すること)。
    ///
    /// 初回停止はすぐに届く。ここで動かしておかないと、作成した側が先に
    /// 停止したときに、新しいスレッドが次の `continue` まで動かない。
    fn adopt_new_thread(&mut self, status: WaitStatus) -> bool {
        const TIMEOUT: Duration = Duration::from_secs(1);
        let Some((new_tid, event)) = self.register_created_thread(status) else {
            return false;
        };
        let deadline = Instant::now() + TIMEOUT;
        while self.pending_initial_stop.contains(&new_tid)
            && !Self::is_thread_dead(new_tid)
            && Instant::now() < deadline
        {
            // メモリを書き換えてから再開するため、先に停止を確かめる。
            if registers::get_regs(new_tid).is_err() {
                std::thread::sleep(Duration::from_micros(50));
                continue;
            }
            if event == libc::PTRACE_EVENT_FORK {
                self.remove_temporary_breakpoints_from(new_tid);
            }
            self.service_internal_stop(new_tid);
        }
        true
    }

    /// `status` が新しいスレッド/プロセスの作成を知らせる停止なら、登録して
    /// tid とイベントの種類を返す。
    pub(super) fn register_created_thread(&mut self, status: WaitStatus) -> Option<(Pid, i32)> {
        let WaitStatus::PtraceEvent(creator, Signal::SIGTRAP, event) = status else {
            return None;
        };
        let is_process = matches!(event, libc::PTRACE_EVENT_FORK | libc::PTRACE_EVENT_VFORK);
        if !is_process && event != libc::PTRACE_EVENT_CLONE {
            return None;
        }
        let new_tid = Pid::from_raw(ptrace::getevent(creator).ok()? as i32);
        if is_process {
            self.processes.insert(new_tid);
        }
        self.register_thread(new_tid);
        // 置き換わったプログラムから作られたものも、同じ新しいプログラムなので、
        // 元のブレークポイントは書き込まない。
        if self.replaced_threads.contains(&creator) {
            self.replaced_threads.insert(new_tid);
        }
        Some((new_tid, event))
    }

    /// `fork` の子にコピーされた、`next` などの一時ブレークポイントを取り除く。
    /// 作成した側のスレッドのためのものなので、子では停止する必要が無い。
    fn remove_temporary_breakpoints_from(&self, tid: Pid) {
        if self.replaced_threads.contains(&tid) {
            return;
        }
        for (&addr, bp) in &self.breakpoints {
            if bp.enabled && self.is_temporary_breakpoint(addr) {
                let _ = bp.remove_from(tid);
            }
        }
    }

    /// フォーカス中でないスレッド `tid` が、ユーザーに報告する必要のない理由
    /// (スレッドの作成・初回停止・`with_thread_paused` の停止・`execve`・
    /// `nostop` のシグナル)で
    /// 停止していれば、処理して再開し、`true` を返す。それ以外の停止は消費
    /// せず、後で `wait_and_report` が報告する。
    /// `exec` で、追跡中のプロセスが別のプログラムに置き換わったことを報告する。
    ///
    /// 置き換わったプログラムには、元のブレークポイントやシンボル情報が合わない。
    /// 古いブレークポイントの `int3` を新しいプログラムに書き込まないよう、
    /// そのプロセスは `replaced_threads` に記録して書き込みの対象から外す。
    /// 終了は従来どおり報告する。置き換わったのがデバッグ対象そのものなら、
    /// 追跡を外して、そこで追跡を終える。
    pub(super) fn on_exec(&mut self, tid: Pid) {
        let process = Self::process_of(tid).unwrap_or(tid);
        let members: Vec<Pid> = self
            .threads
            .iter()
            .copied()
            .filter(|&t| t == tid || Self::process_of(t) == Some(process))
            .collect();
        if self.pid == Some(process) {
            println!("{}", t!("dbg.exec_main", path = self.program.display()));
            for member in members {
                self.on_thread_gone(member);
            }
            self.mark_exited();
            let _ = ptrace::detach(tid, None);
        } else {
            println!("{}", t!("dbg.exec_child", pid = process.as_raw()));
            self.replaced_threads.extend(members);
            self.resume_or_hold(tid);
        }
    }

    fn service_internal_stop(&mut self, tid: Pid) -> bool {
        let peek = WaitPidFlag::WSTOPPED
            | WaitPidFlag::WNOHANG
            | WaitPidFlag::WNOWAIT
            | WaitPidFlag::__WALL;
        let (signal, event) = match waitid(Id::Pid(tid), peek) {
            Ok(WaitStatus::PtraceEvent(_, signal, event)) => (signal, event),
            // リアルタイムシグナルによる停止は、`nix` では表せない。
            Err(Errno::EINVAL) => {
                let _ = self.wait_status(Some(tid), WaitPidFlag::WNOHANG | WaitPidFlag::__WALL);
                self.resume_or_hold(tid);
                return true;
            }
            _ => return false,
        };
        if event == libc::PTRACE_EVENT_EXEC {
            let _ = self.wait_status(Some(tid), WaitPidFlag::WNOHANG | WaitPidFlag::__WALL);
            self.on_exec(tid);
            return true;
        }
        let is_initial = self.pending_initial_stop.contains(&tid);
        let is_pause = signal == Signal::SIGSTOP && self.pending_pause_stop.contains(&tid);
        let is_nostop = event == 0 && self.is_nostop_signal(signal);
        if event == 0 && !is_initial && !is_pause && !is_nostop {
            return false;
        }
        let flags = WaitPidFlag::WNOHANG | WaitPidFlag::__WALL;
        let Ok(status) = self.wait_status(Some(tid), flags) else {
            return false;
        };
        if event != 0 {
            self.adopt_new_thread(status);
        } else if is_initial || is_pause {
            self.pending_initial_stop.remove(&tid);
            if is_pause {
                self.pending_pause_stop.remove(&tid);
            }
            self.prepare_new_thread(tid);
        } else if is_nostop {
            self.take_nostop_signal(status);
        }
        self.resume_or_hold(tid);
        true
    }

    /// スレッド `tid` の停止か終了を待つ。その間も、他のスレッドが作った
    /// 新しいスレッドなどは動かす(`tid` がそれを待っていることがある)。
    ///
    /// プロセスが終了しても、メインスレッドの終了は、他のスレッドをすべて
    /// 回収するまで `waitpid` で受け取れない。メインスレッドだけを待つと
    /// 固まるため、終了したスレッドを回収しながら待つ。
    fn wait_for_thread(&mut self, tid: Pid) -> Result<WaitStatus> {
        let status = self.wait_for_thread_or_other_stop(tid, false)?;
        status.ok_or_else(|| anyhow!("{}", t!("dbg.not_running")))
    }

    /// `wait_for_thread` の本体。`report_others` なら、すぐに終わらないときは
    /// 他のスレッドの停止も処理し、報告した場合は `None` を返す。すぐに終わる
    /// 間は報告しないので、別のスレッドが既に停止していても、短い呼び出しは
    /// 中断せずにまたげる。
    fn wait_for_thread_or_other_stop(
        &mut self,
        tid: Pid,
        report_others: bool,
    ) -> Result<Option<WaitStatus>> {
        const SPINS: u32 = 100;
        const LIFTED_LIMIT: Duration = Duration::from_millis(200);
        const REPORT_AFTER: Duration = Duration::from_millis(500);
        if self.threads.len() <= 1 {
            return Ok(Some(self.wait_status(Some(tid), WaitPidFlag::__WALL)?));
        }
        // 1命令だけ実行するためにブレークポイントを外している間は、他のスレッドが
        // 停止せずに通り抜けないよう、新しく動かさない。ただし、その命令が
        // 他のスレッドを待つシステムコールなら、いつまでも終わらない。
        let lifted = self.breakpoints.values().any(|bp| !bp.enabled);
        let start = Instant::now();
        let mut tries = 0;
        let mut last_passed = start;
        loop {
            match self.wait_status(Some(tid), WaitPidFlag::WNOHANG | WaitPidFlag::__WALL)? {
                WaitStatus::StillAlive => {}
                status => return Ok(Some(status)),
            }
            // 1命令の実行はすぐに終わるため、しばらくは間を置かずに調べる。
            tries += 1;
            if tries > SPINS {
                let may_resume = !lifted || start.elapsed() > LIFTED_LIMIT;
                for other in self.threads.iter().copied().collect::<Vec<_>>() {
                    if other != tid && !(may_resume && self.service_internal_stop(other)) {
                        self.reap_other_thread(other);
                    }
                }
                if report_others
                    && self.locked_tid.is_none()
                    && start.elapsed() > REPORT_AFTER
                    && self.report_other_stops(tid, &mut last_passed)?
                {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        }
    }

    /// `focus` 以外のスレッドの停止を順に処理する。1つでも報告したら `true` を
    /// 返す(残りは消費せず、次の `continue` が報告する)。
    ///
    /// `focus` のための一時ブレークポイントに達したスレッドは、通り過ぎさせる
    /// 間だけ `int3` を外すことになる。その間に `focus` が通り抜けないよう、
    /// `last_passed` から一定の時間を空けて、1つずつ処理する。
    fn report_other_stops(&mut self, focus: Pid, last_passed: &mut Instant) -> Result<bool> {
        const PASS_INTERVAL: Duration = Duration::from_millis(200);
        let peek = WaitPidFlag::WSTOPPED
            | WaitPidFlag::WNOHANG
            | WaitPidFlag::WNOWAIT
            | WaitPidFlag::__WALL;
        for other in self.threads.iter().copied().collect::<Vec<_>>() {
            if other == focus {
                continue;
            }
            // 作成の通知などは `service_internal_stop` が処理する。
            let Ok(WaitStatus::PtraceEvent(_, signal, 0)) = waitid(Id::Pid(other), peek) else {
                continue;
            };
            if signal == Signal::SIGTRAP && self.is_at_temporary_breakpoint(other) {
                if last_passed.elapsed() < PASS_INTERVAL {
                    continue;
                }
                *last_passed = Instant::now();
            }
            if self.report_other_stop(other)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_at_temporary_breakpoint(&self, tid: Pid) -> bool {
        registers::get_regs(tid).is_ok_and(|regs| {
            let addr = regs.rip.wrapping_sub(1);
            self.breakpoints.contains_key(&addr) && self.is_temporary_breakpoint(addr)
        })
    }

    /// 停止中のはずのフォーカス中のスレッドが、外部からの `SIGKILL` や、別の
    /// スレッドの `exit` で既に終了していれば、そのプロセスの終了を報告して
    /// 記録から取り除く。コマンドを実行する前に毎回呼ぶ。
    pub fn detect_termination(&mut self) {
        const TIMEOUT: Duration = Duration::from_secs(1);
        let Some(focus) = self.current_tid.filter(|_| self.is_running()) else {
            return;
        };
        if !Self::is_thread_dead(focus) {
            return;
        }
        let process = Self::process_of(focus).unwrap_or(focus);
        let mut members = self.threads_of_process(process);
        let mut end = None;
        // メインスレッドの終了は、他のスレッドを回収した後に受け取れる。
        let deadline = Instant::now() + TIMEOUT;
        while !members.is_empty() && Instant::now() < deadline {
            members.retain(|&tid| {
                let status = self.reap_dead_thread(tid);
                if tid == process || end.is_none() {
                    end = status.or(end);
                }
                self.threads.contains(&tid)
            });
            std::thread::sleep(Duration::from_micros(200));
        }

        let all_gone = self.processes.is_empty() || self.threads.is_empty();
        if all_gone {
            self.mark_exited();
        }
        let is_child = !all_gone && Some(process) != self.pid;
        match end {
            Some(status) if is_child => Self::report_child_end(process, status),
            Some(WaitStatus::Exited(_, code)) => {
                println!("{}", t!("dbg.process_exited", code = code));
            }
            Some(WaitStatus::Signaled(_, sig, _)) => {
                println!("{}", t!("dbg.process_signaled", sig = sig));
            }
            _ => {}
        }
        if let Some(tid) = self.current_tid.filter(|_| !all_gone) {
            let id = self.canonical_thread_id(tid, 0);
            println!("{}", t!("dbg.thread_switched", id = id, tid = tid.as_raw()));
        }
    }

    /// 終了済みのスレッド `tid` を回収して記録から取り除き、終了状態を返す。
    /// 動作中や停止中のスレッドの状態は消費しない。
    fn reap_dead_thread(&mut self, tid: Pid) -> Option<WaitStatus> {
        if !Self::is_thread_dead(tid) {
            return None;
        }
        match self.wait_status(Some(tid), WaitPidFlag::WNOHANG | WaitPidFlag::__WALL) {
            Ok(WaitStatus::StillAlive) => None,
            result => {
                self.on_thread_gone(tid);
                result.ok()
            }
        }
    }

    /// フォーカス中でないスレッド `tid` が終了していれば回収し、`fork` の子の
    /// 終了なら報告する。回収するまで、親の `waitpid` は子の終了を受け取れない。
    fn reap_other_thread(&mut self, tid: Pid) {
        let is_child = Some(tid) != self.pid && self.processes.contains(&tid);
        let status = self.reap_dead_thread(tid);
        if is_child {
            if let Some(status) = status {
                Self::report_child_end(tid, status);
            }
        }
    }

    pub(super) fn report_child_end(pid: Pid, status: WaitStatus) {
        let pid = pid.as_raw();
        match status {
            WaitStatus::Exited(_, code) => {
                println!("{}", t!("dbg.child_process_exited", pid = pid, code = code));
            }
            WaitStatus::Signaled(_, sig, _) => {
                println!("{}", t!("dbg.child_process_signaled", pid = pid, sig = sig));
            }
            _ => {}
        }
    }

    /// プロセス `process` に属する、追跡中のスレッド。
    fn threads_of_process(&self, process: Pid) -> Vec<Pid> {
        self.threads
            .iter()
            .copied()
            .filter(|&tid| Self::process_of(tid) == Some(process))
            .collect()
    }

    /// `status` が、遅れて届いた `with_thread_paused` の `SIGSTOP` による
    /// 停止なら、記録を消して `true` を返す。
    pub(super) fn take_pause_stop(&mut self, status: WaitStatus) -> bool {
        matches!(status, WaitStatus::Stopped(tid, Signal::SIGSTOP)
            if self.pending_pause_stop.remove(&tid))
    }

    /// スレッド `tid` が終了した際の後始末。`current_tid` がそのスレッドを
    /// 指していた場合は、残っている別のスレッドへフォールバックする
    /// (無ければ `None`)。ロック対象のスレッドが終了した場合は、ロックも
    /// 解除して停止させていた他のスレッドを再開する(ロックしたまま
    /// 全スレッドが止まった状態で固まってしまうのを防ぐ)。
    pub(super) fn on_thread_gone(&mut self, tid: Pid) {
        self.threads.remove(&tid);
        self.thread_ids.retain(|_, &mut t| t != tid);
        self.processes.remove(&tid);
        self.replaced_threads.remove(&tid);
        self.pending_pause_stop.remove(&tid);
        self.pending_initial_stop.remove(&tid);
        self.reported_stops.remove(&tid);
        self.pending_signals.remove(&tid);
        if self.current_tid == Some(tid) {
            self.current_tid = self.threads.iter().next().copied();
        }
        if self.locked_tid == Some(tid) {
            self.locked_tid = None;
            let others: Vec<Pid> = self.threads.iter().copied().collect();
            for other in others {
                self.release_held_thread(other);
            }
        }
    }

    /// `lock` によって停止させたままにしていたスレッドを再開する。単純に
    /// `PTRACE_CONT` するだけだと、対象スレッドがブレークポイントの int3
    /// 実行直後(rip がブレークポイントアドレスの1バイト先)で止まっている
    /// 場合に、命令境界がずれたまま実行を再開してしまい SIGSEGV 等を
    /// 引き起こす。そのため、int3 直後で止まっているスレッドは rip を
    /// 戻したうえでブレークポイントを一時無効化し、シングルステップで
    /// 踏み越えてから再度有効化してから再開する
    /// (`step_over_current_breakpoint` の他スレッド版)。
    pub(super) fn release_held_thread(&mut self, tid: Pid) {
        if self.replaced_threads.contains(&tid) {
            // 置き換わったプログラムには、元のブレークポイントを書き戻さない。
            let _ = self.resume(tid, false);
            return;
        }
        let Ok(mut regs) = registers::get_regs(tid) else {
            return;
        };
        let bp_addr = regs.rip.wrapping_sub(1);
        let was_enabled = self
            .breakpoints
            .get(&bp_addr)
            .map(|bp| bp.enabled)
            .unwrap_or(false);
        if was_enabled {
            regs.rip = bp_addr;
            if registers::set_regs(tid, &regs).is_err() {
                return;
            }
            if let Some(bp) = self.breakpoints.get_mut(&bp_addr) {
                let _ = bp.disable(tid);
            }
            if let Ok(WaitStatus::Stopped(_, sig)) = self.resume_and_wait(tid, true) {
                self.record_signal(tid, sig);
            }
            if let Some(bp) = self.breakpoints.get_mut(&bp_addr) {
                let _ = bp.enable(tid);
            }
        } else if let Some(addr) = self.stale_removed_breakpoint_hit(tid, regs.rip) {
            regs.rip = addr;
            if registers::set_regs(tid, &regs).is_err() {
                return;
            }
        }
        let _ = self.resume(tid, false);
    }

    /// `tid` がロック中でない、またはロックされていなければ再開し、
    /// ロック中で `tid` がロック対象でなければ何もせず停止させたままにする
    /// (`wait_and_report` の各所で「内部的に静かに再開してよいか」の判定に使う)。
    pub(super) fn resume_or_hold(&mut self, tid: Pid) {
        if self.locked_tid.map(|locked| locked == tid).unwrap_or(true) {
            let _ = self.resume(tid, false);
        }
    }

    /// `/proc/<tid>/status` の `State:` 行から、そのスレッドが現在
    /// 実行中(ptrace 停止中でない)かどうかを判定する。`lock` 実行時、
    /// 既に停止しているスレッドへ余計な `SIGSTOP` を送らないために使う。
    pub(super) fn is_thread_running(tid: Pid) -> bool {
        matches!(Self::thread_state(tid), Some('R' | 'S' | 'D'))
    }

    /// スレッド `tid` が終了しているかどうか(まだ回収していないものを含む)。
    fn is_thread_dead(tid: Pid) -> bool {
        matches!(Self::thread_state(tid), None | Some('Z' | 'X'))
    }

    fn thread_state(tid: Pid) -> Option<char> {
        let status = fs::read_to_string(format!("/proc/{}/status", tid.as_raw())).ok()?;
        let state = status
            .lines()
            .find_map(|line| line.strip_prefix("State:"))?;
        state.trim().chars().next()
    }

    /// スレッド `tid` が「ブレークポイントの int3 実行直後」(rip がブレーク
    /// ポイントアドレスの1バイト先)で停止している場合、rip をそのアドレス
    /// まで巻き戻して補正する(実際にその命令を踏み越えさせるのは呼び出し
    /// 側の責務)。`wait_and_report` を経由せず(`lock`/`thread` コマンドなど
    /// から)直接レジスタを見る際に、まだ補正されていない生の rip を
    /// 見せたり、それを起点に `continue` して命令境界がずれ SIGSEGV に
    /// なったりするのを防ぐ。
    fn fixup_breakpoint_rip(&self, tid: Pid) -> Result<registers::Regs> {
        let regs = self.peek_breakpoint_rip(tid)?;
        let _ = registers::set_regs(tid, &regs);
        Ok(regs)
    }

    /// `fixup_breakpoint_rip` の読み取り専用版。レジスタは書き換えず、
    /// 補正後の rip を含む `Regs` の値だけを返す(`info threads` などの
    /// 参照系コマンドで、対象スレッドの状態を勝手に変えたくない場合に使う)。
    fn peek_breakpoint_rip(&self, tid: Pid) -> Result<registers::Regs> {
        let mut regs = registers::get_regs(tid)?;
        let bp_addr = regs.rip.wrapping_sub(1);
        if self.breakpoints.contains_key(&bp_addr) {
            regs.rip = bp_addr;
        } else if let Some(addr) = self.stale_removed_breakpoint_hit(tid, regs.rip) {
            regs.rip = addr;
        }
        Ok(regs)
    }

    /// スレッド `id` をロックする (`lock <n>` コマンド)。以後 `continue`/
    /// `step` 系はこのスレッドのみを実行させる。他の既知のスレッドのうち
    /// 現在実行中のものには `SIGSTOP` を送って停止させる(既に停止中の
    /// ものはそのまま)。新しく作られるスレッドも `wait_and_report` 側で
    /// 自動再開されないようになる(`resume_or_hold` を参照)。
    pub fn lock_thread(&mut self, id: u32) -> Result<()> {
        let tid = self
            .resolve_thread_id(id)
            .ok_or_else(|| anyhow!("{}", t!("dbg.thread_not_found", id = id)))?;
        let display_id = self.canonical_thread_id(tid, id);
        self.report_unreported_hit_before_lock(tid)?;
        let regs = self
            .fixup_breakpoint_rip(tid)
            .map_err(|_| anyhow!("{}", t!("dbg.thread_not_stopped", id = display_id)))?;
        self.locked_tid = Some(tid);
        self.current_tid = Some(tid);
        for &other in &self.threads {
            if other != tid && Self::is_thread_running(other) {
                // `kill(2)` はプロセス宛てなので、ロック対象のスレッド自身が
                // シグナルを受け取ることがある。スレッド宛てに送る。
                // 追跡中のスレッドは tdb が回収するまで tid が再利用されない。
                unsafe {
                    libc::syscall(libc::SYS_tkill, other.as_raw(), libc::SIGSTOP);
                }
            }
        }
        println!(
            "{}",
            t!("dbg.thread_locked", id = display_id, tid = tid.as_raw())
        );
        self.show_stop_location(regs.rip);
        Ok(())
    }

    /// ロックを解除する (`unlock` コマンド)。`lock` で停止させていた他の
    /// スレッドをすべて再開する。
    pub fn unlock_thread(&mut self) -> Result<()> {
        if self.locked_tid.take().is_some() {
            let others: Vec<Pid> = self
                .threads
                .iter()
                .copied()
                .filter(|&tid| Some(tid) != self.current_tid)
                .collect();
            for tid in others {
                self.release_held_thread(tid);
            }
            println!("{}", t!("dbg.thread_unlocked"));
        } else {
            println!("{}", t!("dbg.thread_not_locked"));
        }
        Ok(())
    }

    /// 実行中のスレッド一覧を表示する (`info threads`)。`lock` 中の
    /// スレッドには行末に印を付ける。`fork(2)` 由来の子プロセス(最初に
    /// 起動したプロセス自身とは異なる、独立したアドレス空間を持つもの)
    /// には別途プロセスである旨の印を付ける。
    pub fn list_threads(&self) -> Result<()> {
        self.pid()?;
        let mut items: Vec<(&u32, &Pid)> = self.thread_ids.iter().collect();
        items.sort_by_key(|(id, _)| **id);
        for (id, &tid) in items {
            let current = if Some(tid) == self.current_tid {
                "*"
            } else {
                " "
            };
            let loc = match self.peek_breakpoint_rip(tid) {
                Ok(regs) => {
                    let link_addr = regs.rip.wrapping_sub(self.load_bias);
                    let sym = match self.elf.find_by_addr(link_addr) {
                        Some(s) if link_addr == s.addr => s.name.clone(),
                        Some(s) => format!("{}+{:#x}", s.name, link_addr - s.addr),
                        None => "??".to_string(),
                    };
                    match self.dwarf.lookup(link_addr) {
                        Some(row) => format!(
                            "{:#018x} in {} at {}:{}",
                            regs.rip,
                            sym,
                            row.file.display(),
                            row.line
                        ),
                        None => format!("{:#018x} in {}", regs.rip, sym),
                    }
                }
                Err(_) => "?".to_string(),
            };
            let lock_tag = if self.locked_tid == Some(tid) {
                format!(" {}", t!("dbg.thread_list_locked_tag"))
            } else {
                String::new()
            };
            let process_tag = if Some(tid) != self.pid && self.processes.contains(&tid) {
                format!(" {}", t!("dbg.thread_list_process_tag"))
            } else {
                String::new()
            };
            println!(
                "{} {}: {} ({}){}{}",
                current,
                id,
                tid.as_raw(),
                loc,
                lock_tag,
                process_tag
            );
        }
        Ok(())
    }

    /// フォーカスするスレッドを切り替える (`thread <n>` コマンド)。対象
    /// スレッドが ptrace 停止中でない(バックグラウンドで動いている)場合は
    /// レジスタが読めないため、切り替え自体を拒否する(先にレジスタ読み取り
    /// を試し、成功した場合のみ `current_tid` を更新する。失敗後に
    /// `current_tid` を壊れた状態のまま残さないため)。`lock` 中は
    /// `current_tid` が `locked_tid` とずれると `continue` がロック対象
    /// スレッドを再開できなくなるため、ロック対象以外への切り替えは拒否する。
    pub fn switch_thread(&mut self, id: u32) -> Result<()> {
        let tid = self
            .resolve_thread_id(id)
            .ok_or_else(|| anyhow!("{}", t!("dbg.thread_not_found", id = id)))?;
        let display_id = self.canonical_thread_id(tid, id);
        if let Some(locked) = self.locked_tid {
            if locked != tid {
                bail!("{}", t!("dbg.thread_locked_cannot_switch"));
            }
        }
        let regs = self
            .fixup_breakpoint_rip(tid)
            .map_err(|_| anyhow!("{}", t!("dbg.thread_not_stopped", id = display_id)))?;
        self.current_tid = Some(tid);
        println!(
            "{}",
            t!("dbg.thread_switched", id = display_id, tid = tid.as_raw())
        );
        self.show_stop_location(regs.rip);
        Ok(())
    }

    /// 子プロセスを起動し、execve 直後の初回停止まで待つ。
    pub fn start(&mut self) -> Result<()> {
        if self.is_running() {
            bail!("{}", t!("dbg.already_running"));
        }
        // ブレークポイントは、起動後に `reinstall_breakpoints` で設置し直す。
        self.removed_breakpoints.clear();
        self.leak.reset_for_run();
        self.watchpoints = [None, None, None, None];
        self.wp_ids.clear();
        self.threads.clear();
        self.thread_ids.clear();
        self.next_thread_id = 1;
        self.pending_initial_stop.clear();
        self.reported_stops.clear();
        self.pending_pause_stop.clear();
        self.pending_signals.clear();
        self.locked_tid = None;
        self.processes.clear();
        self.replaced_threads.clear();

        let path = CString::new(self.program.as_os_str().to_str().unwrap())?;
        let mut c_args: Vec<CString> = vec![path.clone()];
        for a in &self.args {
            c_args.push(CString::new(a.as_str())?);
        }

        match unsafe { fork() }.context("fork failed")? {
            ForkResult::Child => {
                ptrace::traceme().expect("PTRACE_TRACEME failed");
                // アドレス空間配置をランダム化させず、シンボル解決したアドレスを
                // そのままブレークポイントに使えるようにする。
                let _ = personality::set(Persona::ADDR_NO_RANDOMIZE);
                let err = execv(&path, &c_args).unwrap_err();
                eprintln!("execv failed: {}", err);
                std::process::exit(127);
            }
            ForkResult::Parent { child } => {
                self.pid = Some(child);
                self.exited = false;
                self.current_tid = Some(child);
                DEBUGGEE_PID.store(child.as_raw(), Ordering::SeqCst);
                if let Err(err) = self.prepare_started_child(child) {
                    // 起動できなかった子を実行中とみなし続けると、次の `run` を
                    // 受け付けられなくなる。
                    self.terminate();
                    return Err(err);
                }
                // `register_thread` は使わない: メインスレッドの初回停止は
                // 直前の `waitpid` で既に消化済みのため、
                // `pending_initial_stop` に入れて二重に読み飛ばしては
                // いけない。
                self.threads.insert(child);
                self.thread_ids.insert(self.next_thread_id, child);
                self.next_thread_id += 1;
                self.processes.insert(child);
            }
        }

        let previous_bias = self.load_bias;
        if self.elf.is_pie {
            self.load_bias = match self.detect_load_bias() {
                Ok(bias) => bias,
                Err(err) => {
                    self.kill()?;
                    return Err(err);
                }
            };
        } else {
            self.load_bias = 0;
        }

        self.reinstall_breakpoints(previous_bias)?;
        for (id, PendingBreak { spec, condition }) in std::mem::take(&mut self.pending_breaks) {
            if let Err(e) = self.install_breakpoint_by_spec(id, &spec, condition) {
                eprintln!(
                    "{}",
                    t!("dbg.bp_install_failed_named", spec = spec, err = e)
                );
            }
        }

        println!(
            "{}",
            t!(
                "dbg.process_started",
                pid = self.pid()?.as_raw(),
                entry = format!("{:#x}", self.entry()),
                pie = if self.elf.is_pie { ", PIE" } else { "" }
            )
        );

        Ok(())
    }

    /// 起動した子が `execv` 直後の停止に達するのを待ち、ptrace の
    /// オプションを設定する。
    fn prepare_started_child(&mut self, child: Pid) -> Result<()> {
        match waitpid(child, None)? {
            WaitStatus::Stopped(_, Signal::SIGTRAP) => {}
            other => {
                if matches!(other, WaitStatus::Exited(..) | WaitStatus::Signaled(..)) {
                    // 刈り取り済みの pid にはシグナルを送らない。
                    self.mark_exited();
                }
                bail!(
                    "{}",
                    t!("dbg.unexpected_initial_stop", other = other : {:?})
                )
            }
        }
        // 新規スレッド (pthread_create 等の clone(2)) に加え、
        // fork(2)/vfork(2) による子プロセスも自動的に ptrace
        // アタッチさせ、`wait_and_report` の
        // `waitpid(None, __WALL)` で検出できるようにする。
        // EXITKILL は、tdb が SIGKILL 等で `kill` を経ずに終了しても
        // デバッグ対象を取り残さないためのもの。ptrace オプションは
        // 自動アタッチされたスレッド/子プロセスにも引き継がれる。
        ptrace::setoptions(
            child,
            Options::PTRACE_O_TRACECLONE
                | Options::PTRACE_O_TRACEFORK
                | Options::PTRACE_O_TRACEVFORK
                | Options::PTRACE_O_TRACEEXEC
                | Options::PTRACE_O_EXITKILL,
        )
        .context("failed to set ptrace options")?;
        Ok(())
    }

    fn detect_load_bias(&self) -> Result<u64> {
        let pid = self.pid()?;
        let path = format!("/proc/{pid}/auxv");
        let auxv = fs::read(&path).with_context(|| t!("dbg.auxv_read_failed", path = &path))?;
        // Linux x86-64 の補助ベクトルはネイティブエンディアンの u64 ペア。
        for entry in auxv.chunks_exact(16) {
            let kind = u64::from_ne_bytes(entry[..8].try_into().unwrap());
            match kind {
                libc::AT_NULL => break,
                libc::AT_ENTRY => {
                    let address = u64::from_ne_bytes(entry[8..].try_into().unwrap());
                    return address
                        .checked_sub(self.elf.entry)
                        .ok_or_else(|| anyhow!("{}", t!("dbg.invalid_pie_entry")));
                }
                _ => {}
            }
        }
        bail!("{}", t!("dbg.auxv_entry_missing", path = &path))
    }

    pub(super) fn runtime_addr(&self, link_addr: u64) -> u64 {
        link_addr.wrapping_add(self.load_bias)
    }

    pub fn kill(&mut self) -> Result<()> {
        self.terminate();
        println!("{}", t!("dbg.process_killed"));
        Ok(())
    }

    /// デバッグ対象が残っていれば強制終了し、プロセスの記録を消す。
    fn terminate(&mut self) {
        if let Some(pid) = self.pid {
            if !self.exited {
                // `ptrace::kill`(`PTRACE_KILL`)は非推奨で信頼できないため、
                // 実際の `SIGKILL` を使う。ただし ptrace 停止中のスレッドは
                // `PTRACE_CONT` 等で一度再開されるまで、送られた致命的
                // シグナルの処理(実際の終了)が遅延することがあるため、
                // 既知の全スレッドに SIGKILL を送ったうえで、停止中のものは
                // 明示的に `PTRACE_CONT` して確実に処理させる。
                for &tid in &self.threads {
                    let _ = nix::sys::signal::kill(tid, Signal::SIGKILL);
                }
                let _ = nix::sys::signal::kill(pid, Signal::SIGKILL);
                for &tid in &self.threads {
                    let _ = ptrace::cont(tid, None);
                }
                // 既知の全スレッドの終了を刈り取る(死んでいれば `waitpid` は
                // 即座に返るはずだが、念のため上限回数付きの `__WALL` ループで
                // 無限ブロックを避ける)。
                for _ in 0..64 {
                    match self.wait_status(None, WaitPidFlag::__WALL) {
                        Ok(WaitStatus::Exited(..)) | Ok(WaitStatus::Signaled(..)) => continue,
                        Ok(_) => continue,
                        Err(_) => break,
                    }
                }
            }
        }
        self.mark_exited();
        self.pid = None;
        self.current_tid = None;
        self.threads.clear();
        self.thread_ids.clear();
        self.pending_initial_stop.clear();
        self.reported_stops.clear();
        self.pending_pause_stop.clear();
        self.pending_signals.clear();
        self.locked_tid = None;
        self.processes.clear();
        self.replaced_threads.clear();
    }

    pub fn program_path(&self) -> &Path {
        &self.program
    }

    pub fn entry(&self) -> u64 {
        self.runtime_addr(self.elf.entry)
    }
}

/// `status` が `exec` の完了を知らせる停止なら、その tid を返す。
pub(super) fn exec_event_tid(status: &WaitStatus) -> Option<Pid> {
    match *status {
        WaitStatus::PtraceEvent(tid, Signal::SIGTRAP, libc::PTRACE_EVENT_EXEC) => Some(tid),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leak::AllocFn;
    use std::path::PathBuf;
    use std::process::Command;

    #[test]
    fn replaced_pie_still_resolves_entry_and_tracks_leaks() {
        let output = Command::new("mktemp").arg("-d").output().unwrap();
        assert!(output.status.success());
        let dir = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
        let target = dir.join("leak_target");
        let replacement = dir.join("replacement");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/leak_target.c");
        let status = Command::new("gcc")
            .args(["-g", "-O0", "-fPIE", "-pie", "-o"])
            .arg(&target)
            .arg(source)
            .status()
            .unwrap();
        assert!(status.success());
        fs::copy(&target, &replacement).unwrap();

        let mut dbg = Debugger::new(target.clone(), Vec::new()).unwrap();
        dbg.set_leak_tracking(true);
        dbg.start().unwrap(); // Returns after the exec stop, before the loader runs.
        let result = (|| -> Result<_> {
            fs::rename(&replacement, &target)?;
            let maps = fs::read_to_string(format!("/proc/{}/maps", dbg.pid()?))?;
            let was_replaced = maps
                .lines()
                .any(|line| line.ends_with(&format!("{} (deleted)", target.display())));
            let original_bias = dbg.load_bias;
            dbg.load_bias = dbg.detect_load_bias()?;
            let resolved_bias = dbg.load_bias;
            dbg.cont()?;
            Ok((was_replaced, original_bias, resolved_bias, dbg.exited))
        })();
        if dbg.is_running() {
            dbg.kill().unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();

        let (was_replaced, original_bias, resolved_bias, exited) = result.unwrap();
        assert!(was_replaced);
        assert_ne!(resolved_bias, 0);
        assert_eq!(resolved_bias, original_bias);
        assert!(exited);
        for (func, size) in [(AllocFn::Malloc, 200), (AllocFn::Calloc, 160)] {
            assert!(
                dbg.leak
                    .live
                    .values()
                    .any(|alloc| alloc.func == func && alloc.size == size),
                "missing {size}-byte allocation from {func:?}"
            );
        }
    }

    #[test]
    fn settle_initial_stop_times_out_while_thread_keeps_running() {
        let output = Command::new("mktemp").arg("-d").output().unwrap();
        assert!(output.status.success());
        let dir = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
        let target = dir.join("sleeper");
        let source = dir.join("sleeper.c");
        fs::write(
            &source,
            "#include <unistd.h>\nint main(void) { sleep(3); return 0; }\n",
        )
        .unwrap();
        let status = Command::new("gcc")
            .args(["-g", "-O0", "-o"])
            .arg(&target)
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());

        let mut dbg = Debugger::new(target.clone(), Vec::new()).unwrap();
        dbg.start().unwrap();
        let tid = dbg.pid().unwrap();
        // 初回停止がまだ届いていない扱いにして、動いているスレッドを再開する。
        // 動いているスレッドは停止を報告しないので、待ちはタイムアウトする。
        dbg.pending_initial_stop.insert(tid);
        nix::sys::ptrace::cont(tid, None).unwrap();
        let started = Instant::now();
        let result = dbg.settle_initial_stop(tid);
        let elapsed = started.elapsed();
        // タイムアウトした初回停止は、まだ未処理のまま残す。
        let still_pending = dbg.pending_initial_stop.contains(&tid);
        if dbg.is_running() {
            dbg.kill().unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(result, Err(Errno::ETIMEDOUT));
        assert!(elapsed >= Duration::from_secs(1), "waited only {elapsed:?}");
        assert!(still_pending);
    }
}
