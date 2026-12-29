use super::breakpoints::is_int3_trap;
use super::process::exec_event_tid;
use super::{Debugger, ReturnTarget};
use crate::breakpoint::Breakpoint;
use crate::registers;
use anyhow::{bail, Result};
use nix::sys::ptrace;
use nix::sys::signal::Signal;
use nix::sys::wait::{WaitPidFlag, WaitStatus};
use nix::unistd::Pid;
use rust_i18n::t;
use std::path::PathBuf;

enum StepStop {
    Exited,
    Signaled,
    /// ブレークポイントで停止 (rip は既にブレークポイントアドレスへ補正済み)。
    Breakpoint(u64),
    /// ハードウェアウォッチポイントで停止(報告メッセージを含む)。
    Watchpoint(String),
    /// ブレークポイント以外の理由で停止した際の rip。
    Other(u64),
    /// シグナルなど、ここまでに報告を済ませた停止。
    Reported,
}

/// `step_over_current_breakpoint` の結果。
enum StepOver {
    /// 通り過ぎた(またはブレークポイントが無かった)。続けて再開してよい。
    Passed,
    /// 停止や終了を報告した。
    Reported,
    /// 別のブレークポイントで停止した。まだ処理も報告もしていない。
    Stopped(WaitStatus),
}

/// `waitpid` で受け取ったイベントを処理した結果。
enum WaitOutcome {
    /// 停止や終了を報告した。
    Reported,
    /// 報告する必要が無く、対象のスレッドを再開した(または止めたままにした)。
    Resumed,
    /// 再開した対象が続けて返した、まだ処理していない状態。
    Again(WaitStatus),
}

/// `finish_undebugged_frame` の結果。
enum FrameFinish {
    /// 呼び出し元まで戻ったか、途中で停止・終了した。
    Stopped,
    /// スタックトップが戻りアドレスではなく、何も実行していない。
    NotInCall,
    /// シグナルや別のスレッドの停止を報告したため、待つのをやめた。
    Interrupted,
}

impl Debugger {
    /// 現在の `rip` に有効なブレークポイントがあれば、それを一時的に元の
    /// バイトへ戻して1命令だけ実行し、書き戻す。この1命令の実行中に
    /// ハードウェアウォッチポイントが発火することがある(例えば
    /// ブレークポイントの直後の命令がちょうど監視対象への書き込みだった
    /// 場合)。また、その命令が不正なメモリアクセスなどでシグナルを受けることも
    /// ある。これらの停止やプロセスの終了は、ここで報告して `Reported` を返す
    /// ので、呼び出し元は、本来予定していた `continue`/`step` を行わないこと。
    fn step_over_current_breakpoint(&mut self) -> Result<StepOver> {
        let pid = self.pid()?;
        let rip = registers::get_regs(pid)?.rip;
        // 停止中に削除されたブレークポイントの位置に追跡用のものを設置し直すと、
        // 記録済みの `free` 等にもう一度当たるため、ここで通り過ぎておく。
        let recorded = self.leak.recorded_stops.get(&pid) == Some(&rip);
        let at_bp = self.breakpoints.get(&rip).is_some_and(|bp| bp.enabled);
        if !at_bp && !recorded {
            self.leak.recorded_stops.remove(&pid);
            return Ok(StepOver::Passed);
        }
        match self.step_instruction()? {
            None => return Ok(StepOver::Reported),
            Some(status) if exec_event_tid(&status).is_some() => return Ok(StepOver::Reported),
            Some(WaitStatus::Exited(tid, code)) => {
                self.mark_thread_exited(tid);
                println!("{}", t!("dbg.process_exited", code = code));
                return Ok(StepOver::Reported);
            }
            Some(WaitStatus::Signaled(tid, sig, _)) => {
                self.mark_thread_exited(tid);
                println!("{}", t!("dbg.process_signaled", sig = sig));
                return Ok(StepOver::Reported);
            }
            Some(status @ WaitStatus::Stopped(_, Signal::SIGTRAP)) => {
                // `nostop` のシグナルのハンドラの中で、ブレークポイントに達した。
                if is_int3_trap(pid) {
                    return Ok(StepOver::Stopped(status));
                }
                if let Some(msg) = self.check_watchpoint_hit()? {
                    self.report_watchpoint(msg)?;
                    return Ok(StepOver::Reported);
                }
            }
            Some(WaitStatus::Stopped(tid, sig)) => {
                self.report_signal_stop(tid, sig);
                return Ok(StepOver::Reported);
            }
            Some(_) => {}
        }
        Ok(StepOver::Passed)
    }

    /// ウォッチポイントのトリガー報告メッセージを表示し、現在の停止位置
    /// (ソース行/逆アセンブル)も続けて表示する。
    fn report_watchpoint(&mut self, msg: String) -> Result<()> {
        println!("{}", msg);
        let pid = self.pid()?;
        let regs = registers::get_regs(pid)?;
        self.show_stop_location(regs.rip);
        Ok(())
    }

    pub fn cont(&mut self) -> Result<()> {
        let pid = self.pid()?;
        if Self::is_thread_running(pid) {
            // 停止していたプロセスが終了し、動作中の別のプロセスにフォーカスが
            // 移っている。再開は不要で、次の停止を待つだけでよい。
            return self.wait_and_report(None);
        }
        match self.step_over_current_breakpoint()? {
            StepOver::Passed => {}
            StepOver::Reported => return Ok(()),
            StepOver::Stopped(status) => return self.wait_and_report(Some(status)),
        }
        if self.leak.enabled {
            self.ensure_leak_breakpoints_installed();
        }
        self.resume_other_stopped_threads();
        let pid = self.pid()?;
        self.resume(pid, false)?;
        let result = self.wait_and_report(None);
        if self.leak.enabled {
            self.uninstall_leak_breakpoints();
        }
        result
    }

    /// `continue` のとき、報告済みでフォーカス外に停止しているスレッドも再開
    /// する(GDB と同様)。報告していない保留中の停止は、報告されるまで残す。
    /// 停止していたのが `int3` の直後なら、`release_held_thread` が1命令
    /// 踏み越えてから再開する。`lock` 中は、ロック対象だけを動かす。
    fn resume_other_stopped_threads(&mut self) {
        if self.locked_tid.is_some() {
            return;
        }
        let others: Vec<Pid> = self
            .reported_stops
            .iter()
            .copied()
            .filter(|&tid| {
                Some(tid) != self.current_tid
                    && self.threads.contains(&tid)
                    && !Self::is_thread_running(tid)
            })
            .collect();
        for tid in others {
            self.release_held_thread(tid);
        }
    }

    /// `lock` 中に報告せず停止させたスレッドが、ブレークポイントの `int3` の
    /// 直後で止まっていれば、`rip` をそのブレークポイントまで戻す。`unlock`
    /// 後に再開すると同じ `int3` を再び実行し、ヒットとして報告される
    /// (踏み越えてしまうと、このヒットは失われる)。
    fn hold_breakpoint_hit(&mut self, tid: Pid) {
        let Ok(mut regs) = registers::get_regs(tid) else {
            return;
        };
        let bp_addr = regs.rip.wrapping_sub(1);
        if self.breakpoints.get(&bp_addr).is_some_and(|bp| bp.enabled) && !is_single_step_trap(tid)
        {
            regs.rip = bp_addr;
            let _ = registers::set_regs(tid, &regs);
        }
    }

    /// `lock` の対象 `tid` が、まだ報告していないブレークポイントのヒット
    /// (`int3` の直後で停止)で止まっていれば、それを今報告する。報告せずに
    /// ロックして `continue` すると、そのヒットを踏み越えて失われる。
    pub(super) fn report_unreported_hit_before_lock(&mut self, tid: Pid) -> Result<()> {
        let Ok(regs) = registers::get_regs(tid) else {
            return Ok(());
        };
        let bp_addr = regs.rip.wrapping_sub(1);
        let unreported = self.breakpoints.get(&bp_addr).is_some_and(|bp| bp.enabled)
            && !is_single_step_trap(tid);
        if !unreported {
            return Ok(());
        }
        self.current_tid = Some(tid);
        // 既存のロックが対象の停止を取り込まないよう、一時的に外す。
        let previous_lock = self.locked_tid.take();
        let mut status = WaitStatus::Stopped(tid, Signal::SIGTRAP);
        let outcome = loop {
            match self.handle_wait_status(status) {
                Ok(WaitOutcome::Reported) => {
                    self.note_reported_stop();
                    break Ok(());
                }
                Ok(WaitOutcome::Resumed) => break Ok(()),
                Ok(WaitOutcome::Again(next)) => status = next,
                Err(err) => break Err(err),
            }
        };
        self.locked_tid = previous_lock;
        outcome
    }

    pub fn stepi(&mut self) -> Result<()> {
        self.resume_other_stopped_threads();
        let Some(status) = self.step_instruction()? else {
            return Ok(());
        };
        self.wait_and_report(Some(status))
    }

    /// call 命令をまたいでステップ実行する (機械語命令単位)。
    pub fn nexti(&mut self) -> Result<()> {
        self.resume_other_stopped_threads();
        let pid = self.pid()?;
        let regs = registers::get_regs(pid)?;
        let code = self.read_mem_for_display(regs.rip, 16).unwrap_or_default();
        if let Some(len) = call_instruction_len(&code) {
            let ret_addr = regs.rip + len as u64;
            let had_bp = self.breakpoints.contains_key(&ret_addr);
            if !had_bp {
                let mut tmp = Breakpoint::new(ret_addr);
                tmp.enable(pid)?;
                self.breakpoints.insert(ret_addr, tmp);
            }
            let prev_target = self.skip_target.replace(ReturnTarget {
                tid: pid,
                addr: ret_addr,
                rsp: regs.rsp,
            });
            let result = self.cont();
            self.skip_target = prev_target;
            if !had_bp && !self.exited {
                self.remove_breakpoint(ret_addr)?;
            }
            result
        } else {
            self.stepi()
        }
    }

    /// フォーカス中のスレッドが `addr` で停止し、`nexti`/`up` が待っている
    /// 呼び出しから戻ったところかどうか。
    pub(super) fn is_skip_target_reached(&self, addr: u64) -> Result<bool> {
        let Some(target) = self.skip_target else {
            return Ok(false);
        };
        let pid = self.pid()?;
        Ok(target.is_reached(pid, addr, registers::get_regs(pid)?.rsp))
    }

    /// `addr` が `nexti`/`up` の戻り先で、ユーザーのブレークポイントでは
    /// ないかどうか。
    fn is_internal_skip_target(&self, addr: u64) -> bool {
        self.skip_target.is_some_and(|target| target.addr == addr)
            && !self.bp_ids.values().any(|&a| a == addr)
    }

    /// 実際の機械語命令をちょうど1つだけ実行し、結果の wait 状態を返す。
    /// 現在の `rip` に有効なブレークポイントがある場合は、その `0xCC` を
    /// 一時的に元のバイトへ戻してから1命令実行し、書き戻す
    /// (`step_over_current_breakpoint` と違い、常にちょうど1命令だけ進む)。
    fn single_step_raw(&mut self) -> Result<WaitStatus> {
        let pid = self.pid()?;
        self.leak.recorded_stops.remove(&pid);
        let regs = registers::get_regs(pid)?;
        let at_bp = self
            .breakpoints
            .get(&regs.rip)
            .map(|bp| bp.enabled)
            .unwrap_or(false);
        if at_bp {
            if let Some(bp) = self.breakpoints.get_mut(&regs.rip) {
                bp.disable(pid)?;
            }
        }
        let status = self.resume_and_wait(pid, true)?;
        if at_bp
            && !matches!(status, WaitStatus::Exited(..) | WaitStatus::Signaled(..))
            && exec_event_tid(&status).is_none()
        {
            if let Some(bp) = self.breakpoints.get_mut(&regs.rip) {
                bp.enable(pid)?;
            }
        }
        Ok(status)
    }

    /// `single_step_raw` と同じだが、途中で `nostop` のシグナルを受けたら、
    /// ハンドラを最後まで実行してから1命令進める。ハンドラの中のブレーク
    /// ポイントなどで停止すれば、その状態を返す。別のスレッドの停止を報告して
    /// 待つのをやめた場合は `None` を返す。
    fn step_instruction(&mut self) -> Result<Option<WaitStatus>> {
        let pid = self.pid()?;
        loop {
            let from = registers::get_regs(pid)?.rip;
            let status = self.single_step_raw()?;
            let Some((rip, rsp)) = self.silent_signal_origin.take() else {
                return Ok(Some(status));
            };
            if !matches!(status, WaitStatus::Stopped(_, Signal::SIGTRAP))
                || !is_at_handler_entry(pid)
            {
                return Ok(Some(status));
            }

            let had_bp = self.breakpoints.contains_key(&rip);
            if !had_bp {
                let mut tmp = Breakpoint::new(rip);
                tmp.enable(pid)?;
                self.breakpoints.insert(rip, tmp);
            }
            let status = self.cont_until_return(rip, rsp);
            let mut has_returned = false;
            if matches!(status, Ok(Some(WaitStatus::Stopped(_, Signal::SIGTRAP)))) {
                let mut regs = registers::get_regs(pid)?;
                if is_int3_trap(pid) && regs.rip.wrapping_sub(1) == rip && regs.rsp >= rsp {
                    regs.rip = rip;
                    registers::set_regs(pid, &regs)?;
                    has_returned = true;
                }
            }
            let is_gone = matches!(
                status,
                Ok(Some(WaitStatus::Exited(..) | WaitStatus::Signaled(..)))
            );
            if !had_bp && !self.exited && !is_gone {
                self.remove_breakpoint(rip)?;
            }
            // システムコールの途中で受けた場合は、命令の実行を終えている。
            if !has_returned || rip != from {
                return status;
            }
        }
    }

    /// addr のシンボル名 (関数名) を解決する。見つからなければ "??"。
    pub(super) fn symbol_at(&self, runtime_addr: u64) -> String {
        self.elf
            .find_by_addr(runtime_addr.wrapping_sub(self.load_bias))
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "??".to_string())
    }

    /// `waitpid` の結果を `step`/`next` 向けに分類する。プロセス終了/シグナル
    /// 終了はここでメッセージ表示と `self.exited` の更新まで行う。
    /// ブレークポイントの `int3` を踏んだ場合は `rip` をその場で補正する。
    fn classify_wait(&mut self, status: WaitStatus) -> Result<StepStop> {
        if exec_event_tid(&status).is_some() {
            // 置き換わったプログラムは追跡しない(`on_exec` で処理済み)。
            return Ok(StepStop::Exited);
        }
        match status {
            WaitStatus::Exited(tid, code) => {
                self.mark_thread_exited(tid);
                println!("{}", t!("dbg.process_exited", code = code));
                Ok(StepStop::Exited)
            }
            WaitStatus::Signaled(tid, sig, _) => {
                self.mark_thread_exited(tid);
                println!("{}", t!("dbg.process_signaled", sig = sig));
                Ok(StepStop::Signaled)
            }
            WaitStatus::Stopped(_, Signal::SIGTRAP) => {
                if let Some(msg) = self.check_watchpoint_hit()? {
                    return Ok(StepStop::Watchpoint(msg));
                }
                let pid = self.pid()?;
                let mut regs = registers::get_regs(pid)?;
                let bp_addr = regs.rip.wrapping_sub(1);
                if self.breakpoints.contains_key(&bp_addr) && !is_single_step_trap(pid) {
                    regs.rip = bp_addr;
                    registers::set_regs(pid, &regs)?;
                    // `nexti`/`up`/`next` などが内部で使う一時ブレークポイントは
                    // `bp_ids` に登録されない。ユーザーが設置した本物の
                    // ブレークポイントだけを「停止」として扱う。
                    if self.bp_ids.values().any(|&a| a == bp_addr)
                        && self.breakpoint_condition_matches(bp_addr)?
                    {
                        Ok(StepStop::Breakpoint(bp_addr))
                    } else {
                        Ok(StepStop::Other(bp_addr))
                    }
                } else {
                    Ok(StepStop::Other(regs.rip))
                }
            }
            WaitStatus::Stopped(tid, sig) => {
                self.report_signal_stop(tid, sig);
                Ok(StepStop::Reported)
            }
            other => {
                println!("{}", t!("dbg.unexpected_wait", other = other : {:?}));
                Ok(StepStop::Reported)
            }
        }
    }

    /// `addr` にユーザーが設置した有効なブレークポイントがあり、条件が
    /// 成立しているかどうか。
    fn user_breakpoint_matches(&self, addr: u64) -> Result<bool> {
        Ok(self.breakpoints.get(&addr).is_some_and(|bp| bp.enabled)
            && self.bp_ids.values().any(|&a| a == addr)
            && self.breakpoint_condition_matches(addr)?)
    }

    /// `step`/`next` 用の `classify_wait`。シングルステップで `rip` が
    /// ブレークポイントのアドレスに達した時点では `int3` はまだ実行されて
    /// おらず、次の `single_step_raw` が一時的に外して踏み越えてしまうため、
    /// ここで停止として扱う。`from` は実行前の `rip`。`rep` 命令のように
    /// 同じアドレスに留まる間は、同じブレークポイントを報告し直さない。
    fn classify_line_step(&mut self, status: WaitStatus, from: u64) -> Result<StepStop> {
        match self.classify_wait(status)? {
            StepStop::Other(rip) if rip != from && self.user_breakpoint_matches(rip)? => {
                Ok(StepStop::Breakpoint(rip))
            }
            stop => Ok(stop),
        }
    }

    fn report_breakpoint(&self, addr: u64) {
        let sym = self.symbol_at(addr);
        println!(
            "{}",
            t!("dbg.bp_hit", addr = format!("{:#x}", addr), sym = sym)
        );
        self.show_stop_location(addr);
    }

    /// `rip` が `start_line` とは別の行の (is_stmt な) 位置であれば、その行を
    /// 表示して `true` を返す(`step`/`next` はそこで停止する)。
    fn report_new_line(&self, rip: u64, start_line: &Option<(PathBuf, u32)>) -> bool {
        let Some(row) = self.dwarf.lookup(rip.wrapping_sub(self.load_bias)) else {
            return false;
        };
        let line = Some((row.file.clone(), row.line));
        if !row.is_stmt || line == *start_line {
            return false;
        }
        if !self.print_source_context(&row.file, row.line) {
            println!("{}:{}", row.file.display(), row.line);
        }
        true
    }

    /// `finish_undebugged_frame` で進んだ位置で停止すべきなら、理由を表示して
    /// `true` を返す。戻った位置が既に次の行の先頭のことがあるため、1命令
    /// だけの行を飛ばさないよう、次の命令を実行する前に調べる。
    fn report_stop_after_undebugged_frame(
        &mut self,
        start_line: &Option<(PathBuf, u32)>,
    ) -> Result<bool> {
        if let Some(msg) = self.check_watchpoint_hit()? {
            self.report_watchpoint(msg)?;
            return Ok(true);
        }
        let rip = registers::get_regs(self.pid()?)?.rip;
        if self.user_breakpoint_matches(rip)? {
            self.report_breakpoint(rip);
            return Ok(true);
        }
        Ok(self.report_new_line(rip, start_line))
    }

    /// ソース行単位でステップイン実行する。DWARF 行情報を使い、行番号が
    /// 変わる(かつ is_stmt な)アドレスまで機械語命令を1つずつ実行する。
    /// `call` 命令も1命令として実行されるだけなので、呼び出し先に自然に
    /// ステップインする。デバッグ情報の無い関数(共有ライブラリ等)に入った
    /// 場合は、戻りアドレスまで実行してから行単位のステップを続ける。
    pub fn step_line(&mut self) -> Result<()> {
        let result = self.step_line_inner();
        self.note_reported_stop();
        result
    }

    fn step_line_inner(&mut self) -> Result<()> {
        self.pid()?;
        self.resume_other_stopped_threads();
        let pid = self.pid()?;
        let start_line = {
            let regs = registers::get_regs(pid)?;
            let link_ip = regs.rip.wrapping_sub(self.load_bias);
            self.dwarf.lookup(link_ip).map(|r| (r.file.clone(), r.line))
        };

        loop {
            let from = registers::get_regs(pid)?.rip;
            let Some(status) = self.step_instruction()? else {
                return Ok(());
            };
            match self.classify_line_step(status, from)? {
                StepStop::Exited | StepStop::Signaled | StepStop::Reported => return Ok(()),
                StepStop::Breakpoint(addr) => {
                    self.report_breakpoint(addr);
                    return Ok(());
                }
                StepStop::Watchpoint(msg) => {
                    println!("{}", msg);
                    let pid = self.pid()?;
                    let regs = registers::get_regs(pid)?;
                    self.show_stop_location(regs.rip);
                    return Ok(());
                }
                StepStop::Other(rip) => {
                    let link_ip = rip.wrapping_sub(self.load_bias);
                    match self.dwarf.lookup(link_ip) {
                        Some(_) if self.report_new_line(rip, &start_line) => return Ok(()),
                        Some(_) => continue,
                        None => {
                            match self.finish_undebugged_frame(from)? {
                                FrameFinish::Stopped => {}
                                FrameFinish::NotInCall => {
                                    self.show_stop_location(rip);
                                    return Ok(());
                                }
                                FrameFinish::Interrupted => return Ok(()),
                            }
                            if self.exited {
                                return Ok(());
                            }
                            if self.report_stop_after_undebugged_frame(&start_line)? {
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }

    /// ソース行単位でステップオーバー実行する (`step_line` と同じだが、
    /// `call` 命令に差しかかった場合は呼び出し先には入らず、戻りアドレスに
    /// 一時ブレークポイントを置いて `continue` することで丸ごと実行する)。
    pub fn next_line(&mut self) -> Result<()> {
        let result = self.next_line_inner();
        self.note_reported_stop();
        result
    }

    fn next_line_inner(&mut self) -> Result<()> {
        self.pid()?;
        self.resume_other_stopped_threads();
        let pid = self.pid()?;
        let start_line = {
            let regs = registers::get_regs(pid)?;
            let link_ip = regs.rip.wrapping_sub(self.load_bias);
            self.dwarf.lookup(link_ip).map(|r| (r.file.clone(), r.line))
        };

        loop {
            let regs = registers::get_regs(pid)?;
            let code = self.read_mem_for_display(regs.rip, 16).unwrap_or_default();
            let (status, temp_bp) = match call_instruction_len(&code) {
                Some(len) => {
                    let ret_addr = regs.rip + len as u64;
                    match self.run_over_call(ret_addr, regs.rsp)? {
                        Some((status, is_temp)) => (status, Some(ret_addr).filter(|_| is_temp)),
                        None => return Ok(()),
                    }
                }
                None => match self.step_instruction()? {
                    Some(status) => (status, None),
                    None => return Ok(()),
                },
            };

            let stop = self.classify_line_step(status, regs.rip)?;
            // 一時ブレークポイントの削除は rip 補正 (classify_wait) の後で行う。
            // 先に消してしまうと、それが原因の SIGTRAP かどうか判定できず
            // rip がブレークポイント直後の1バイトずれた位置のままになる。
            if let Some(ret_addr) = temp_bp {
                if !matches!(stop, StepStop::Exited | StepStop::Signaled) {
                    self.remove_breakpoint(ret_addr)?;
                }
            }

            match stop {
                StepStop::Exited | StepStop::Signaled | StepStop::Reported => return Ok(()),
                StepStop::Breakpoint(addr) => {
                    self.report_breakpoint(addr);
                    return Ok(());
                }
                StepStop::Watchpoint(msg) => {
                    println!("{}", msg);
                    let pid = self.pid()?;
                    let regs = registers::get_regs(pid)?;
                    self.show_stop_location(regs.rip);
                    return Ok(());
                }
                StepStop::Other(rip) => {
                    let link_ip = rip.wrapping_sub(self.load_bias);
                    match self.dwarf.lookup(link_ip) {
                        Some(_) if self.report_new_line(rip, &start_line) => return Ok(()),
                        Some(_) => continue,
                        None if temp_bp == Some(rip) => {
                            self.show_stop_location(rip);
                            return Ok(());
                        }
                        None => {
                            match self.finish_undebugged_frame(regs.rip)? {
                                FrameFinish::Stopped => {}
                                FrameFinish::NotInCall => {
                                    self.show_stop_location(rip);
                                    return Ok(());
                                }
                                FrameFinish::Interrupted => return Ok(()),
                            }
                            if self.exited {
                                return Ok(());
                            }
                            if self.report_stop_after_undebugged_frame(&start_line)? {
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }

    /// 戻りアドレス `ret_addr` に一時ブレークポイントを置いて `continue` する
    /// (`call` をまたいで実行する処理の共通部分)。`step_over_current_breakpoint`
    /// の実行中にプロセスが終了した場合や、別のスレッドの停止を報告して待つのを
    /// やめた場合は `Ok(None)` を返す(呼び出し元はメッセージ表示済みとして
    /// 扱ってよい)。それ以外の場合は wait 状態と、
    /// このブレークポイントが呼び出し元にとって一時的なもの(既存のもの
    /// ではなく今回新たに設置した)かどうかを返す。一時ブレークポイントの
    /// 削除は、呼び出し元が `rip` 補正を済ませた後に行うこと
    /// (先に削除すると、それが原因の SIGTRAP かどうか判定できなくなる)。
    /// `rsp` は `call` を実行する前の値。
    fn run_over_call(&mut self, ret_addr: u64, rsp: u64) -> Result<Option<(WaitStatus, bool)>> {
        let pid = self.pid()?;
        let had_bp = self.breakpoints.contains_key(&ret_addr);
        if !had_bp {
            let mut tmp = Breakpoint::new(ret_addr);
            tmp.enable(pid)?;
            self.breakpoints.insert(ret_addr, tmp);
        }
        match self.step_over_current_breakpoint()? {
            StepOver::Passed => {}
            StepOver::Reported => {
                if !had_bp && !self.exited {
                    self.remove_breakpoint(ret_addr)?;
                }
                return Ok(None);
            }
            StepOver::Stopped(status) => return Ok(Some((status, !had_bp))),
        }
        let status = self.cont_until_return(ret_addr, rsp);
        if !had_bp && !self.exited && !matches!(status, Ok(Some(_))) {
            self.remove_breakpoint(ret_addr)?;
        }
        Ok(status?.map(|status| (status, !had_bp)))
    }

    /// フォーカス中のスレッドを再開し、`ret_addr` の一時ブレークポイントか、
    /// それ以外の理由で停止するまで待つ。`rsp` は戻ったときの値。再帰の奥で
    /// 同じアドレスに達しただけの場合や、ウォッチポイントの有効範囲を調べる
    /// 内部用のもの、条件が成立しないものに達した場合は、そのまま通り過ぎる。
    /// 別のスレッドの停止を報告して待つのをやめた場合は `None` を返す。
    fn cont_until_return(&mut self, ret_addr: u64, rsp: u64) -> Result<Option<WaitStatus>> {
        let pid = self.pid()?;
        let target = ReturnTarget {
            tid: pid,
            addr: ret_addr,
            rsp,
        };
        loop {
            let Some(status) = self.resume_until_stop(pid)? else {
                return Ok(None);
            };
            if !matches!(status, WaitStatus::Stopped(_, Signal::SIGTRAP)) {
                return Ok(Some(status));
            }
            if !is_int3_trap(pid) {
                if self.clear_stale_watch_hit(pid)? {
                    continue;
                }
                return Ok(Some(status));
            }
            let mut regs = registers::get_regs(pid)?;
            let addr = regs.rip.wrapping_sub(1);
            if !self.breakpoints.contains_key(&addr)
                || target.is_reached(pid, addr, regs.rsp)
                || self.leaves_watch_scope(pid, addr, regs.rsp)
            {
                return Ok(Some(status));
            }
            // 条件は、元の命令の位置に戻した状態で評価する。
            let after_int3 = regs.rip;
            regs.rip = addr;
            registers::set_regs(pid, &regs)?;
            if self.user_breakpoint_matches(addr).unwrap_or(true) {
                regs.rip = after_int3;
                registers::set_regs(pid, &regs)?;
                return Ok(Some(status));
            }
            let status = self.single_step_raw()?;
            if !matches!(status, WaitStatus::Stopped(_, Signal::SIGTRAP))
                || !is_single_step_trap(pid)
                || registers::read_dr(pid, 6)? & 0b1111 != 0
            {
                return Ok(Some(status));
            }
        }
    }

    /// デバッグ情報のないコードに入ってしまった際、スタックトップの
    /// 戻りアドレス(`call` 直後なのでまだ `rsp` の指す位置にある)まで
    /// 一時ブレークポイントで実行を進める。`from` は直前に実行した命令の
    /// アドレス。
    ///
    /// `main` やスレッド関数、コールバックの最後の `ret` でデバッグ情報の
    /// ない呼び出し元へ戻った場合など、スタックトップが戻りアドレスでない
    /// ときは、何も実行せずに `NotInCall` を返す。無関係な値を戻りアドレスと
    /// みなすと、読み書きできないアドレスでエラーになるだけでなく、データ
    /// 領域に `int3` を書き込んでしまう恐れがある。
    fn finish_undebugged_frame(&mut self, from: u64) -> Result<FrameFinish> {
        let pid = self.pid()?;
        let regs = registers::get_regs(pid)?;
        let executed = self.read_mem_for_display(from, 4).unwrap_or_default();
        if is_ret_instruction(&executed) {
            return Ok(FrameFinish::NotInCall);
        }
        let ret_bytes = self.read_mem(regs.rsp, 8)?;
        let ret_addr = u64::from_ne_bytes(ret_bytes.try_into().unwrap());
        if !self.follows_call_instruction(ret_addr) {
            return Ok(FrameFinish::NotInCall);
        }

        let had_bp = self.breakpoints.contains_key(&ret_addr);
        if !had_bp {
            let mut tmp = Breakpoint::new(ret_addr);
            tmp.enable(pid)?;
            self.breakpoints.insert(ret_addr, tmp);
        }
        let status = self.cont_until_return(ret_addr, regs.rsp.wrapping_add(8));
        let Ok(Some(status)) = status else {
            if !had_bp && !self.exited {
                self.remove_breakpoint(ret_addr)?;
            }
            return status.map(|_| FrameFinish::Interrupted);
        };
        let mut finish = FrameFinish::Stopped;
        match status {
            WaitStatus::Exited(tid, code) => {
                self.mark_thread_exited(tid);
                println!("{}", t!("dbg.process_exited", code = code));
            }
            WaitStatus::Signaled(tid, sig, _) => {
                self.mark_thread_exited(tid);
                println!("{}", t!("dbg.process_signaled", sig = sig));
            }
            WaitStatus::Stopped(_, Signal::SIGTRAP) => {
                let mut regs = registers::get_regs(pid)?;
                let hit_addr = regs.rip.wrapping_sub(1);
                if self.breakpoints.contains_key(&hit_addr) {
                    regs.rip = hit_addr;
                    registers::set_regs(pid, &regs)?;
                }
            }
            WaitStatus::Stopped(tid, sig) => {
                self.report_signal_stop(tid, sig);
                finish = FrameFinish::Interrupted;
            }
            _ => {}
        }
        if !had_bp && !self.exited {
            self.remove_breakpoint(ret_addr)?;
        }
        Ok(finish)
    }

    /// `addr` の直前に `call` 命令があるか(= 戻りアドレスとしてあり得るか)。
    pub(super) fn follows_call_instruction(&self, addr: u64) -> bool {
        // プレフィックスを含めても、call 命令はこの長さに収まる。
        const MAX_CALL_LEN: u64 = 9;
        (2..=MAX_CALL_LEN).any(|len| {
            addr.checked_sub(len)
                .and_then(|start| self.read_mem_for_display(start, len as usize).ok())
                .is_some_and(|bytes| call_instruction_len(&bytes) == Some(len as usize))
        })
    }

    /// 現在の関数の呼び出し元へ戻るまで実行を再開する (rbp チェインの
    /// 戻りアドレスに一時ブレークポイントを置いて continue する)。
    pub fn up(&mut self) -> Result<()> {
        let pid = self.pid()?;
        let regs = registers::get_regs(pid)?;
        if regs.rbp == 0 {
            bail!("{}", t!("dbg.no_frame_pointer"));
        }
        let ret_addr = self.read_mem(regs.rbp + 8, 8)?;
        let ret_addr = u64::from_ne_bytes(ret_addr.try_into().unwrap());
        if ret_addr == 0 {
            bail!("{}", t!("dbg.no_caller_addr"));
        }

        let had_bp = self.breakpoints.contains_key(&ret_addr);
        if !had_bp {
            let mut tmp = Breakpoint::new(ret_addr);
            tmp.enable(pid)?;
            self.breakpoints.insert(ret_addr, tmp);
        }
        let prev_target = self.skip_target.replace(ReturnTarget {
            tid: pid,
            addr: ret_addr,
            rsp: regs.rbp.wrapping_add(16),
        });
        self.cont()?;
        self.skip_target = prev_target;
        if !had_bp && !self.exited {
            self.remove_breakpoint(ret_addr)?;
        }
        Ok(())
    }

    /// `waitpid` の結果を報告する。メモリリーク追跡用の内部ブレークポイント
    /// (malloc 等のエントリ/戻りアドレス捕捉)を踏んだ場合は、その場で
    /// 追跡処理(`handle_leak_breakpoint`)だけを行って報告はせず、
    /// そのブレークポイントを一時的に元へ戻して1命令実行→再度 `continue`
    /// してループを続ける(ユーザーには見えない)。
    /// マルチスレッドのデバッグ対象に対応するため、特定の tid ではなく
    /// `waitpid(None, __WALL)` でスレッドグループ内のどのスレッドのイベント
    /// も受け取る。呼び出し元(`cont`/`stepi`)は事前に `current_tid` だけを
    /// `continue`/`step` させているが、他のスレッドは(新規作成されたものも
    /// 含め)バックグラウンドで自由に動いているため、それらのイベントも
    /// ここで捌く必要がある:
    /// - 新規スレッド (`PTRACE_EVENT_CLONE`) は登録してそのまま `continue` する。
    /// - 新規プロセス (`PTRACE_EVENT_FORK`/`PTRACE_EVENT_VFORK`) も同様に
    ///   登録するが、独立したアドレス空間を持つため `processes` にも
    ///   加える(ブレークポイントの多重インストール対象を決めるため)。
    /// - 既知でない tid の SIGTRAP は、新規スレッド/プロセスの自動アタッチ
    ///   直後の初回停止とみなして登録し、`continue` する。
    /// - 追跡中の他のスレッドがブレークポイント/シグナルで停止した場合は、
    ///   `current_tid` をそのスレッドへ切り替えたうえで報告する
    ///   (GDB の all-stop ほど厳密ではないが、「発火したスレッドへ
    ///   フォーカスが移る」という体験は再現する)。
    fn wait_and_report(&mut self, mut initial_status: Option<WaitStatus>) -> Result<()> {
        loop {
            let status = match initial_status.take() {
                Some(status) => status,
                None => self.wait_status(None, WaitPidFlag::__WALL)?,
            };
            match self.handle_wait_status(status)? {
                WaitOutcome::Reported => {
                    self.note_reported_stop();
                    return Ok(());
                }
                WaitOutcome::Resumed => {}
                WaitOutcome::Again(status) => initial_status = Some(status),
            }
        }
    }

    /// 利用者に報告した停止のスレッド(フォーカス中)を記録する。
    fn note_reported_stop(&mut self) {
        if let Some(tid) = self.current_tid.filter(|tid| self.threads.contains(tid)) {
            self.reported_stops.insert(tid);
        }
    }

    /// `step`/`next` がフォーカス中のスレッドを待っている間に、別のスレッド
    /// `tid` の停止を処理する。報告すべき停止なら、`continue` と同じように
    /// フォーカスを移して報告し、`true` を返す。条件が成立しないブレーク
    /// ポイントなどなら静かに再開し、フォーカスは変えない。
    pub(super) fn report_other_stop(&mut self, tid: Pid) -> Result<bool> {
        let focus = self.current_tid;
        let flags = WaitPidFlag::WNOHANG | WaitPidFlag::__WALL;
        let mut status = self.wait_status(Some(tid), flags)?;
        if status == WaitStatus::StillAlive {
            return Ok(false);
        }
        loop {
            match self.handle_wait_status(status)? {
                WaitOutcome::Reported => {
                    self.note_reported_stop();
                    return Ok(true);
                }
                WaitOutcome::Resumed => break,
                WaitOutcome::Again(next) => status = next,
            }
        }
        if focus.is_some_and(|focus| self.threads.contains(&focus)) {
            self.current_tid = focus;
        }
        Ok(false)
    }

    /// `waitpid` で受け取った1つのイベントを処理する
    /// (詳細は `wait_and_report` を参照)。
    fn handle_wait_status(&mut self, status: WaitStatus) -> Result<WaitOutcome> {
        if let Some(tid) = exec_event_tid(&status) {
            self.on_exec(tid);
            return Ok(if self.exited {
                WaitOutcome::Reported
            } else {
                WaitOutcome::Resumed
            });
        }
        if let WaitStatus::PtraceEvent(creator, Signal::SIGTRAP, _) = status {
            // 初回停止は、このループが受け取ったときに処理する。
            self.register_created_thread(status);
            self.resume_or_hold(creator);
            return Ok(WaitOutcome::Resumed);
        }

        if let WaitStatus::PtraceSyscall(tid) = status {
            // リアルタイムシグナルは、停止を報告せずに対象へ渡す。
            self.resume_or_hold(tid);
            return Ok(WaitOutcome::Resumed);
        }

        if let WaitStatus::Stopped(tid, sig) = status {
            // 未登録なら念のため登録する(通常は CLONE イベント側で
            // 先に登録済みのはずだが、イベントが逆順で届く可能性に備える)。
            self.register_thread(tid);
            if self.pending_initial_stop.remove(&tid) {
                // TRACECLONE による新規スレッドの自動アタッチ直後の初回
                // 停止。カーネル/タイミングにより SIGTRAP のことも
                // SIGSTOP のこともあるため、シグナル種別を問わず
                // 無条件に読み飛ばす(ただし `lock` 中でロック対象外の
                // スレッドなら、`resume_or_hold` が判断して停止させたまま
                // にする)。確実に停止しているこの時点で、ウォッチ
                // ポイントを反映する。
                self.prepare_new_thread(tid);
                self.resume_or_hold(tid);
                return Ok(WaitOutcome::Resumed);
            }
            if self.take_pause_stop(status) {
                // 停止が遅れて間に合わなかった設定を、ここで反映する。
                self.prepare_new_thread(tid);
                self.resume_or_hold(tid);
                return Ok(WaitOutcome::Resumed);
            }
            if self.locked_tid.map(|locked| locked != tid).unwrap_or(false) {
                // `lock` 中でロック対象以外のスレッドの停止(`lock` 時に
                // 送った `SIGSTOP` によるものが典型)。報告せず、
                // 停止させたままにする(再開しない)。他のシグナルは、`unlock`
                // で再開するときに渡す。
                if sig == Signal::SIGTRAP {
                    self.hold_breakpoint_hit(tid);
                }
                self.record_signal(tid, sig);
                return Ok(WaitOutcome::Resumed);
            }
            if self.take_nostop_signal(status) {
                self.resume_or_hold(tid);
                return Ok(WaitOutcome::Resumed);
            }
        }

        if let WaitStatus::Stopped(tid, Signal::SIGTRAP) = status {
            // 取り除く前のブレークポイントで停止していたスレッド。もう
            // 停止する理由が無いので、元の命令から静かに再開する。
            let mut regs = registers::get_regs(tid)?;
            if let Some(addr) = self.removed_breakpoint_hit(tid, regs.rip) {
                regs.rip = addr;
                registers::set_regs(tid, &regs)?;
                // 取り除いたときに動作中だった `fork` の子には、まだ
                // `int3` が残っている。
                let _ = self.removed_breakpoints[&addr].remove_from(tid);
                self.resume_or_hold(tid);
                return Ok(WaitOutcome::Resumed);
            }
            if self.clear_stale_watch_hit(tid)? {
                self.resume_or_hold(tid);
                return Ok(WaitOutcome::Resumed);
            }
        }

        match status {
            WaitStatus::Exited(tid, code) => {
                let was_process_leader = Some(tid) != self.pid && self.processes.contains(&tid);
                self.on_thread_gone(tid);
                if self.processes.is_empty() || self.threads.is_empty() {
                    self.mark_exited();
                    println!("{}", t!("dbg.process_exited", code = code));
                    return Ok(WaitOutcome::Reported);
                }
                if was_process_leader {
                    println!(
                        "{}",
                        t!("dbg.child_process_exited", pid = tid.as_raw(), code = code)
                    );
                }
                return Ok(WaitOutcome::Resumed);
            }
            WaitStatus::Signaled(tid, sig, _) => {
                let was_process_leader = Some(tid) != self.pid && self.processes.contains(&tid);
                self.on_thread_gone(tid);
                if self.processes.is_empty() || self.threads.is_empty() {
                    self.mark_exited();
                    println!("{}", t!("dbg.process_signaled", sig = sig));
                    return Ok(WaitOutcome::Reported);
                }
                if was_process_leader {
                    println!(
                        "{}",
                        t!("dbg.child_process_signaled", pid = tid.as_raw(), sig = sig)
                    );
                }
                return Ok(WaitOutcome::Resumed);
            }
            WaitStatus::Stopped(tid, Signal::SIGTRAP) => {
                self.current_tid = Some(tid);
                let pid = tid;
                if let Some(msg) = self.check_watchpoint_hit()? {
                    self.report_watchpoint(msg)?;
                    return Ok(WaitOutcome::Reported);
                }
                let mut regs = registers::get_regs(pid)?;
                let bp_addr = regs.rip.wrapping_sub(1);
                if self.breakpoints.contains_key(&bp_addr) && !is_single_step_trap(pid) {
                    regs.rip = bp_addr;
                    registers::set_regs(pid, &regs)?;
                    if self.leak.enabled && self.handle_leak_breakpoint(bp_addr)? {
                        match self.step_over_current_breakpoint()? {
                            StepOver::Passed => {}
                            StepOver::Reported => return Ok(WaitOutcome::Reported),
                            StepOver::Stopped(status) => return Ok(WaitOutcome::Again(status)),
                        }
                        self.resume(pid, false)?;
                        return Ok(WaitOutcome::Resumed);
                    }
                    if !self.is_skip_target_reached(bp_addr)?
                        && (self.is_internal_scope_breakpoint(bp_addr)
                            || self.is_internal_skip_target(bp_addr)
                            || self.is_temporary_breakpoint(bp_addr)
                            || !self.breakpoint_condition_matches(bp_addr)?)
                    {
                        // Preserve faults, exits, and watchpoints encountered while
                        // executing the instruction hidden by a false condition.
                        let status = self.single_step_raw()?;
                        if matches!(status, WaitStatus::Stopped(_, Signal::SIGTRAP))
                            && is_single_step_trap(pid)
                        {
                            if let Some(msg) = self.check_watchpoint_hit()? {
                                self.report_watchpoint(msg)?;
                                return Ok(WaitOutcome::Reported);
                            }
                            self.resume(pid, false)?;
                        } else {
                            return Ok(WaitOutcome::Again(status));
                        }
                        return Ok(WaitOutcome::Resumed);
                    }
                    let sym = self.symbol_at(bp_addr);
                    println!(
                        "{}",
                        t!("dbg.bp_hit", addr = format!("{:#x}", bp_addr), sym = sym)
                    );
                    self.show_stop_location(bp_addr);
                    return Ok(WaitOutcome::Reported);
                } else {
                    println!(
                        "{}",
                        t!("dbg.stopped_sigtrap", rip = format!("{:#x}", regs.rip))
                    );
                    return Ok(WaitOutcome::Reported);
                }
            }
            WaitStatus::Stopped(tid, sig) => {
                self.current_tid = Some(tid);
                self.report_signal_stop(tid, sig);
                return Ok(WaitOutcome::Reported);
            }
            other => {
                println!("{}", t!("dbg.unexpected_wait", other = other : {:?}));
                return Ok(WaitOutcome::Reported);
            }
        }
    }
}

fn is_single_step_trap(pid: Pid) -> bool {
    // シグナルを渡して1命令進めると、ハンドラの先頭で、`si_code` が `SIGTRAP`
    // の停止になる。
    ptrace::getsiginfo(pid)
        .is_ok_and(|info| matches!(info.si_code, libc::TRAP_TRACE | libc::SIGTRAP))
}

/// シグナルを渡して1命令進めた結果、ハンドラの先頭で停止しているかどうか。
fn is_at_handler_entry(pid: Pid) -> bool {
    ptrace::getsiginfo(pid).is_ok_and(|info| info.si_code == libc::SIGTRAP)
}

/// 先頭が near return (`ret` / `ret imm16`、`rep`/`bnd` 付きを含む) かどうか。
fn is_ret_instruction(bytes: &[u8]) -> bool {
    let opcode = bytes.iter().find(|b| !matches!(b, 0xF2 | 0xF3));
    matches!(opcode, Some(0xC3 | 0xC2))
}

/// 先頭が call 命令であればその命令長を返す。
/// legacy prefix / REX prefix と、E8 (call rel32) および FF /2, /3 (call r/m) に対応。
fn call_instruction_len(bytes: &[u8]) -> Option<usize> {
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3 | 0x2E | 0x36 | 0x3E | 0x26 | 0x64 | 0x65 => {
                i += 1;
            }
            _ => break,
        }
    }
    if i < bytes.len() && (0x40..=0x4F).contains(&bytes[i]) {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    match bytes[i] {
        0xE8 => Some(i + 5),
        0xFF => {
            let modrm = *bytes.get(i + 1)?;
            let reg = (modrm >> 3) & 0x7;
            if reg != 2 && reg != 3 {
                return None;
            }
            let md = modrm >> 6;
            let rm = modrm & 0x7;
            let mut len = i + 2; // opcode + modrm
            let mut has_sib = false;
            if md != 3 && rm == 4 {
                has_sib = true;
                len += 1;
            }
            let disp = match md {
                0 => {
                    if rm == 5 || (has_sib && bytes.get(i + 2).map(|b| b & 0x7) == Some(5)) {
                        4
                    } else {
                        0
                    }
                }
                1 => 1,
                2 => 4,
                _ => 0,
            };
            len += disp;
            Some(len)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{call_instruction_len, is_ret_instruction};

    #[test]
    fn call_length_accounts_for_prefixes_modrm_sib_and_displacement() {
        let calls: &[(&[u8], usize)] = &[
            (&[0xe8, 0, 0, 0, 0], 5),
            (&[0x66, 0x48, 0xff, 0xd0], 4),
            (&[0xff, 0x18], 2),
            (&[0xff, 0x15, 0, 0, 0, 0], 6),
            (&[0xff, 0x14, 0x25, 0, 0, 0, 0], 7),
            (&[0xff, 0x54, 0x24, 0x08], 4),
            (&[0xff, 0x90, 0, 0, 0, 0], 6),
        ];
        for (bytes, expected) in calls {
            assert_eq!(call_instruction_len(bytes), Some(*expected), "{bytes:x?}");
        }
    }

    #[test]
    fn non_calls_and_missing_opcodes_or_modrm_bytes_are_rejected() {
        let non_calls: &[&[u8]] = &[&[], &[0x48], &[0xff], &[0xff, 0xe0], &[0x90]];
        for bytes in non_calls {
            assert_eq!(call_instruction_len(bytes), None, "{bytes:x?}");
        }
    }

    #[test]
    fn return_instructions_are_recognized_with_prefixes_and_operands() {
        for bytes in [&[0xc3][..], &[0xc2, 8, 0], &[0xf3, 0xc3], &[0xf2, 0xc3]] {
            assert!(is_ret_instruction(bytes), "{bytes:x?}");
        }
        for bytes in [
            &[][..],
            &[0xf3],
            &[0xe8, 0xc3],
            &[0xe9, 0, 0, 0],
            &[0xff, 0xd0],
        ] {
            assert!(!is_ret_instruction(bytes), "{bytes:x?}");
        }
    }
}
