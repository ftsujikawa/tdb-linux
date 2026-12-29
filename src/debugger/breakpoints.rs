use super::{parse_addr, source_path_matches, Debugger, PendingBreak, WatchScope, Watchpoint};
use crate::breakpoint::{Breakpoint, INT3};
use crate::disasm;
use crate::dwarf_info;
use crate::elf_info::Symbol;
use crate::registers;
use anyhow::{anyhow, bail, Result};
use nix::sys::ptrace;
use nix::unistd::Pid;
use rust_i18n::t;
use std::path::PathBuf;

impl Debugger {
    pub fn break_at_spec(&mut self, spec: &str) -> Result<()> {
        self.break_at_spec_with_condition(spec, None)
    }

    pub fn break_at_spec_with_condition(
        &mut self,
        spec: &str,
        condition: Option<&str>,
    ) -> Result<()> {
        if let Some(condition) = condition {
            crate::expr::validate(condition)?;
        }
        if !spec.starts_with('*') && !self.is_running() {
            self.pending_breaks.insert(
                self.next_bp_id,
                PendingBreak {
                    spec: spec.to_string(),
                    condition: condition.map(str::to_string),
                },
            );
            self.next_bp_id += 1;
            println!("{}", t!("dbg.pending_break_deferred", spec = spec));
            return Ok(());
        }
        let id = self.next_bp_id;
        let condition = condition.map(str::to_string);
        if let Some(hex) = spec.strip_prefix('*') {
            let addr = parse_addr(hex)?;
            // 実行時アドレスは起動するまで決まらないため、実行中以外は
            // 受け付けない。
            if !self.is_running() {
                bail!("{}", t!("dbg.bp_addr_needs_process"));
            }
            self.install_breakpoint(id, addr, format!("*{:#x}", addr), condition)?;
        } else {
            self.install_breakpoint_by_spec(id, spec, condition)?;
        }
        // 設置に失敗した場合は番号を消費しない。
        self.next_bp_id += 1;
        Ok(())
    }

    /// Evaluate in the stopped thread after restoring RIP. Errors leave the target stopped.
    pub(super) fn breakpoint_condition_matches(&self, addr: u64) -> Result<bool> {
        match self
            .breakpoints
            .get(&addr)
            .and_then(|bp| bp.condition.as_deref())
        {
            Some(condition) => crate::expr::eval(condition, self)
                .map(|v| v.is_truthy())
                .map_err(|err| {
                    anyhow!(
                        "{}",
                        t!("dbg.bp_condition_failed", condition = condition, err = err)
                    )
                }),
            None => Ok(true),
        }
    }

    /// `関数名` または `ファイル名:行番号` のどちらかとして解釈しブレーク
    /// ポイントを設置する。コロンを含み、コロンの右側が数値として解釈
    /// できれば `ファイル名:行番号` として扱い、そうでなければ関数名として
    /// 扱う。
    pub(super) fn install_breakpoint_by_spec(
        &mut self,
        id: u32,
        spec: &str,
        condition: Option<String>,
    ) -> Result<()> {
        if let Some((file_part, line_part)) = spec.rsplit_once(':') {
            if let Ok(line) = line_part.trim().parse::<u32>() {
                return self.install_breakpoint_by_location(id, file_part.trim(), line, condition);
            }
        }
        self.install_breakpoint_by_name(id, spec, condition)
    }

    fn install_breakpoint_by_name(
        &mut self,
        id: u32,
        name: &str,
        condition: Option<String>,
    ) -> Result<()> {
        let sym = self
            .elf
            .find_by_name(name)
            .ok_or_else(|| anyhow!("{}", t!("dbg.symbol_not_found", name = name)))?
            .clone();
        let entry_addr = self.runtime_addr(sym.addr);
        let addr = self.skip_prologue_addr(&sym, entry_addr);
        self.install_breakpoint(id, addr, name.to_string(), condition)
    }

    /// `ファイル名:行番号` にブレークポイントを設置する。指定行に実行可能な
    /// コードが無い場合(空行・宣言のみの行等)は、同じファイル内で指定行
    /// 以上の最小の行番号を持つ行に設置する(GDB と同様のフォールバック)。
    fn install_breakpoint_by_location(
        &mut self,
        id: u32,
        file_part: &str,
        line: u32,
        condition: Option<String>,
    ) -> Result<()> {
        let (link_addr, file, actual_line) = self.resolve_file_line(file_part, line)?;
        let addr = self.runtime_addr(link_addr);
        self.install_breakpoint(
            id,
            addr,
            format!("{}:{}", file.display(), actual_line),
            condition,
        )
    }

    /// `file_part`(フルパス・ファイル名・パスの末尾部分一致のいずれか、
    /// `list` の `resolve_source_file` と同じ照合ルール)に一致するファイル
    /// の行番号テーブルの中から、`line` 以上の最小の行番号を持つ行を探し、
    /// そのリンク時アドレス・ファイルパス・実際の行番号を返す。
    fn resolve_file_line(&self, file_part: &str, line: u32) -> Result<(u64, PathBuf, u32)> {
        let mut candidates: Vec<&dwarf_info::LineRow> = self
            .dwarf
            .lines()
            .iter()
            .filter(|r| !r.end_sequence && r.is_stmt && source_path_matches(&r.file, file_part))
            .collect();
        if candidates.is_empty() {
            bail!("{}", t!("dbg.file_lineinfo_not_found", file = file_part));
        }
        candidates.sort_by_key(|r| (r.line, r.addr));
        let row = candidates
            .into_iter()
            .find(|r| r.line >= line)
            .ok_or_else(|| {
                anyhow!(
                    "{}",
                    t!("dbg.no_code_after_line", file = file_part, line = line)
                )
            })?;
        Ok((row.addr, row.file.clone(), row.line))
    }

    /// 関数シンボル `sym` (実行時エントリアドレス `entry_addr`) について、
    /// プロローグを過ぎた位置のアドレスを求める。DWARF 行情報があればそれを
    /// 使い、無ければ命令列を見て簡易ヒューリスティックで判定する。
    fn skip_prologue_addr(&self, sym: &Symbol, entry_addr: u64) -> u64 {
        let low = sym.addr;
        let high = if sym.size > 0 {
            low + sym.size
        } else {
            self.elf
                .symbols
                .iter()
                .map(|s| s.addr)
                .filter(|&a| a > low)
                .min()
                .unwrap_or(low + 0x1000)
        };
        if let Some(link_skip) = self.dwarf.skip_prologue(low, high) {
            return self.runtime_addr(link_skip);
        }
        match self.read_mem(entry_addr, 32) {
            Ok(bytes) if !bytes.is_empty() => disasm::skip_prologue_heuristic(&bytes, entry_addr),
            _ => entry_addr,
        }
    }

    /// 同じアドレスに2つ以上のブレークポイントを設定できないようにする
    /// (`self.breakpoints` は既にアドレスをキーにしているため、1アドレス
    /// につき1つの実体しか持てない。ここで事前にはじくことで、既存の
    /// ブレークポイントが黙って上書きされたり、`bp_ids` に同じアドレスを
    /// 指す番号が複数できたりするのを防ぐ)。
    fn install_breakpoint(
        &mut self,
        id: u32,
        addr: u64,
        label: String,
        condition: Option<String>,
    ) -> Result<()> {
        let existing_id = self
            .bp_ids
            .iter()
            .find_map(|(&id, &a)| (a == addr).then_some(id));
        if let Some(existing_id) = existing_id {
            bail!(
                "{}",
                t!(
                    "dbg.bp_addr_in_use",
                    addr = format!("{:#x}", addr),
                    id = existing_id
                )
            );
        }
        self.bp_ids.insert(id, addr);
        // ウォッチポイントの有効範囲を調べるための内部用のものが既にあれば、
        // それをユーザーのブレークポイントとしても使う。
        let mut bp = self
            .breakpoints
            .remove(&addr)
            .unwrap_or_else(|| Breakpoint::new(addr));
        bp.condition = condition;
        if self.is_running() {
            if let Some(tid) = self.current_tid {
                if let Err(e) = bp.enable(tid) {
                    eprintln!("{}", t!("dbg.bp_install_failed", err = e));
                }
                // 別のメモリを持つプロセス(`fork` の親子)にも反映する。
                // 動作中なら一瞬だけ止める。
                if bp.enabled {
                    self.for_each_other_process(|_, tid| {
                        let _ = bp.install_in(tid);
                    });
                }
            }
        }
        self.breakpoints.insert(addr, bp);
        println!(
            "{}",
            t!(
                "dbg.bp_set",
                id = id,
                label = label,
                addr = format!("{:#x}", addr)
            )
        );
        Ok(())
    }

    /// 前回の実行で設定したブレークポイントを、番号と条件を保ったまま、
    /// 起動直後のプロセスに設置し直す。追跡用などの一時的なものは破棄する。
    /// 共有ライブラリ内のように、起動直後にはまだマップされていない
    /// アドレスには設置できないため、警告を表示して取り除く。
    pub(super) fn reinstall_breakpoints(&mut self, previous_bias: u64) -> Result<()> {
        let pid = self.pid()?;
        let mut previous = std::mem::take(&mut self.breakpoints);
        let mut ids: Vec<_> = self.bp_ids.drain().collect();
        ids.sort_unstable();
        for (id, old_addr) in ids {
            let addr = self.runtime_addr(old_addr.wrapping_sub(previous_bias));
            let mut bp = Breakpoint::new(addr);
            bp.condition = previous.remove(&old_addr).and_then(|bp| bp.condition);
            match bp.enable(pid) {
                Ok(()) => {
                    self.bp_ids.insert(id, addr);
                    self.breakpoints.insert(addr, bp);
                }
                Err(err) => eprintln!(
                    "{}",
                    t!(
                        "dbg.bp_reinstall_failed",
                        id = id,
                        addr = format!("{:#x}", addr),
                        err = err
                    )
                ),
            }
        }
        Ok(())
    }

    pub fn list_breakpoints(&self) {
        let mut ids: Vec<u32> = self
            .bp_ids
            .keys()
            .chain(self.pending_breaks.keys())
            .copied()
            .collect();
        if ids.is_empty() {
            println!("{}", t!("dbg.no_breakpoints"));
            return;
        }
        ids.sort_unstable();
        for id in ids {
            // 起動時に解決するものは、アドレスがまだ決まっていない。
            if let Some(PendingBreak { spec, condition }) = self.pending_breaks.get(&id) {
                println!("{}: {} {}", id, spec, t!("dbg.bp_inactive"));
                if let Some(condition) = condition {
                    println!("    if {}", condition);
                }
                continue;
            }
            let addr = &self.bp_ids[&id];
            let link_addr = addr.wrapping_sub(self.load_bias);
            let sym = match self.elf.find_by_addr(link_addr) {
                Some(s) if link_addr == s.addr => s.name.clone(),
                Some(s) => format!("{}+{:#x}", s.name, link_addr - s.addr),
                None => "?".to_string(),
            };
            let enabled =
                self.is_running() && self.breakpoints.get(addr).is_some_and(|bp| bp.enabled);
            let loc = match self.dwarf.lookup(link_addr) {
                Some(row) => format!(" at {}:{}", row.file.display(), row.line),
                None => String::new(),
            };
            let inactive = if enabled {
                String::new()
            } else {
                t!("dbg.bp_inactive").to_string()
            };
            println!("{}: {:#x} <{}>{} {}", id, addr, sym, loc, inactive);
            if let Some(condition) = self
                .breakpoints
                .get(addr)
                .and_then(|bp| bp.condition.as_deref())
            {
                println!("    if {}", condition);
            }
        }
    }

    /// ブレークポイント `id` を削除する。`id` がウォッチポイントのもので
    /// あれば、`delete_watchpoint` に委ねる(GDB と同様、`delete` はどちらの
    /// 種類の番号も受け付ける)。
    pub fn delete_breakpoint(&mut self, id: u32) -> Result<()> {
        if self.wp_ids.contains_key(&id) {
            return self.delete_watchpoint(id);
        }
        if self.pending_breaks.remove(&id).is_some() {
            println!("{}", t!("dbg.bp_deleted", id = id));
            return Ok(());
        }
        let addr = self
            .bp_ids
            .remove(&id)
            .ok_or_else(|| anyhow!("{}", t!("dbg.bp_not_found", id = id)))?;
        if self.is_watch_scope_end(addr) {
            // 内部用としては引き続き必要なので、条件だけを取り除く。
            if let Some(bp) = self.breakpoints.get_mut(&addr) {
                bp.condition = None;
            }
        } else {
            self.remove_breakpoint(addr)?;
            if self.is_running() {
                self.for_each_other_process(|dbg, tid| {
                    if let Some(bp) = dbg.removed_breakpoints.get(&addr) {
                        let _ = bp.remove_from(tid);
                    }
                });
            }
        }
        println!("{}", t!("dbg.bp_deleted", id = id));
        Ok(())
    }

    /// `addr` のブレークポイント(一時的なものを含む)をメモリと記録から
    /// 取り除く。書き込みには ptrace 停止中のスレッドが必要なため、確実に
    /// 停止しているフォーカス中のスレッドを使い、別プロセスのメモリにも
    /// 反映するため他のスレッドからもベストエフォートで書き戻す。
    pub(super) fn remove_breakpoint(&mut self, addr: u64) -> Result<()> {
        let Some(mut bp) = self.breakpoints.remove(&addr) else {
            return Ok(());
        };
        let Some(focus) = self.current_tid.filter(|_| !self.exited) else {
            return Ok(());
        };
        for &tid in &self.threads {
            if tid != focus {
                let _ = bp.remove_from(tid);
            }
        }
        let result = bp.disable(focus);
        // 元の命令自体が int3 なら、そこでの停止はプログラム自身のもの。
        if bp.orig_byte() != INT3 {
            self.removed_breakpoints.insert(addr, bp);
        }
        result
    }

    /// スレッド `tid` が、既に取り除いたブレークポイントの `int3` を実行した
    /// 直後で停止していれば、本来の命令のアドレスを返す。
    pub(super) fn removed_breakpoint_hit(&self, tid: Pid, rip: u64) -> Option<u64> {
        let addr = rip.wrapping_sub(1);
        (self.removed_breakpoints.contains_key(&addr)
            && !self.breakpoints.contains_key(&addr)
            && is_int3_trap(tid))
        .then_some(addr)
    }

    /// `removed_breakpoint_hit` の、停止してから時間が経っているスレッド用。
    /// 隣接するブレークポイントで報告済み(rip 補正済み)の停止と
    /// 取り違えないよう、`rip` 自体がブレークポイントの場合は除く。
    pub(super) fn stale_removed_breakpoint_hit(&self, tid: Pid, rip: u64) -> Option<u64> {
        if self.breakpoints.contains_key(&rip) || self.removed_breakpoints.contains_key(&rip) {
            return None;
        }
        self.removed_breakpoint_hit(tid, rip)
    }

    // ---- ウォッチポイント ----

    /// 変数を監視する (`watch <変数名>`)。まず現在の PC のスコープの
    /// ローカル変数/仮引数を探し、無ければグローバル変数を探す
    /// (`show globals` と同じ探索)。前者は、関数から戻った時点で監視を
    /// 終えられるように、現在の関数呼び出しと結び付ける。
    pub fn watch_variable(&mut self, name: &str) -> Result<()> {
        let pid = self.pid()?;
        let regs = registers::get_regs(pid)?;
        if self
            .dwarf
            .find_variable(regs.rip.wrapping_sub(self.load_bias), name)
            .is_some()
        {
            let (location, var) = self.resolve_variable(name)?;
            let addr = location.address()?;
            let scope = self.watch_scope(addr, &var, &regs);
            return self.install_watchpoint(
                addr,
                var.ty.byte_size() as u8,
                name.to_string(),
                scope,
            );
        }
        let var = self
            .dwarf
            .globals()
            .iter()
            .find(|v| v.name == name)
            .ok_or_else(|| anyhow!("{}", t!("dbg.var_not_found", name = name)))?;
        let addr = self.eval_location(&var.location, None, &regs)?.address()?;
        self.install_watchpoint(addr, var.ty.byte_size() as u8, name.to_string(), None)
    }

    /// 現在の関数の変数 `var` (アドレス `addr`) が有効な関数呼び出しを
    /// 求める。`static` 変数のようにフレームの外にあるものや、呼び出し元が
    /// 分からない場合は `None`(自動では監視を終えない)。
    fn watch_scope(
        &self,
        addr: u64,
        var: &dwarf_info::VarInfo,
        regs: &registers::Regs,
    ) -> Option<WatchScope> {
        /// 関数が `rsp` を下げずに使える領域 (System V ABI の red zone)。
        const RED_ZONE: u64 = 128;
        let cfa = self.call_frame_cfa(regs, var.location.context).ok()?;
        // スタックで渡された仮引数は、CFA より上(呼び出し元のフレーム)にある。
        if !var.is_param && !(regs.rsp.saturating_sub(RED_ZONE)..cfa).contains(&addr) {
            return None;
        }
        let bytes = self.read_mem(cfa.checked_sub(8)?, 8).ok()?;
        let ret_addr = bytes_to_u64(&bytes);
        self.follows_call_instruction(ret_addr)
            .then_some(WatchScope {
                tid: self.current_tid?,
                cfa,
                ret_addr,
            })
    }

    /// `addr` が、ウォッチポイントの有効範囲の終わりを検出するための
    /// ブレークポイントの位置かどうか。
    pub(super) fn is_watch_scope_end(&self, addr: u64) -> bool {
        self.watchpoints
            .iter()
            .flatten()
            .any(|wp| wp.scope.is_some_and(|scope| scope.ret_addr == addr))
    }

    /// `tid` が `addr` で停止し、いずれかのウォッチポイントの有効範囲を
    /// 抜けたところかどうか。
    pub(super) fn leaves_watch_scope(&self, tid: Pid, addr: u64, rsp: u64) -> bool {
        self.watchpoints
            .iter()
            .flatten()
            .any(|wp| wp.scope.is_some_and(|scope| scope.is_left(tid, addr, rsp)))
    }

    /// 戻り先のブレークポイントを通らずに(`longjmp` や、別のスレッドが
    /// それを一時的に外している間に)関数を抜け、フレームが別の呼び出しに
    /// 使われているかどうか。戻りアドレスは、関数が続いている間は変わらない。
    fn is_frame_overwritten(&self, scope: &WatchScope) -> bool {
        self.read_mem(scope.cfa - 8, 8)
            .is_ok_and(|bytes| bytes_to_u64(&bytes) != scope.ret_addr)
    }

    /// `is_watch_scope_end` のうち、ユーザーのブレークポイントではないもの。
    /// 再帰呼び出しや別のスレッドが到達しても、停止として報告しない。
    pub(super) fn is_internal_scope_breakpoint(&self, addr: u64) -> bool {
        self.is_watch_scope_end(addr) && !self.bp_ids.values().any(|&a| a == addr)
    }

    /// `next`/`nexti`/`up` などが戻り先に置いた、一時的なものかどうか。
    pub(super) fn is_temporary_breakpoint(&self, addr: u64) -> bool {
        !self.is_watch_scope_end(addr)
            && !self.bp_ids.values().any(|&a| a == addr)
            && !self.leak.entries.contains_key(&addr)
            && !self.leak.pending.contains_key(&addr)
    }

    /// ハードウェアウォッチポイントを設置する (`watch` コマンド)。`addr` は
    /// `len` (1/2/4/8) バイト境界に整列している必要がある(x86-64 のデバッグ
    /// レジスタの制約)。DR0-DR3 の空きスロットを探して使うため、最大4つまで。
    pub fn add_watchpoint(&mut self, addr: u64, len: u8, label: String) -> Result<()> {
        self.install_watchpoint(addr, len, label, None)
    }

    fn install_watchpoint(
        &mut self,
        addr: u64,
        len: u8,
        label: String,
        scope: Option<WatchScope>,
    ) -> Result<()> {
        if ![1u8, 2, 4, 8].contains(&len) {
            bail!("{}", t!("dbg.watch_bad_size"));
        }
        if addr % len as u64 != 0 {
            bail!(
                "{}",
                t!(
                    "dbg.watch_unaligned",
                    addr = format!("{:#x}", addr),
                    len = len
                )
            );
        }
        self.pid()?;
        let slot = self
            .watchpoints
            .iter()
            .position(|w| w.is_none())
            .ok_or_else(|| anyhow!("{}", t!("dbg.watch_max")))?;

        let bytes = self.read_mem(addr, len as usize)?;
        let last_value = bytes_to_u64(&bytes);
        let current = self.pid()?;
        self.install_watch_slot(current, slot, addr, len)?;

        if let Some(WatchScope { ret_addr, .. }) = scope {
            if !self.breakpoints.contains_key(&ret_addr) {
                let mut bp = Breakpoint::new(ret_addr);
                bp.enable(current)?;
                self.breakpoints.insert(ret_addr, bp);
            }
        }

        let id = self.next_bp_id;
        self.next_bp_id += 1;
        self.wp_ids.insert(id, slot);
        self.watchpoints[slot] = Some(Watchpoint {
            addr,
            len,
            label: label.clone(),
            last_value,
            scope,
        });
        // DR レジスタはスレッドごとの状態なので、他の全スレッドにも設定する
        // (新しく作られるスレッドには、初回停止時に設定する)。
        self.sync_watchpoints_in_other_threads();
        println!(
            "{}",
            t!(
                "dbg.watch_set",
                id = id,
                label = label,
                addr = format!("{:#x}", addr),
                len = len
            )
        );
        Ok(())
    }

    pub fn list_watchpoints(&self) {
        if self.wp_ids.is_empty() {
            println!("{}", t!("dbg.no_watchpoints"));
            return;
        }
        let mut items: Vec<(&u32, &usize)> = self.wp_ids.iter().collect();
        items.sort_by_key(|(id, _)| **id);
        for (id, &slot) in items {
            if let Some(wp) = &self.watchpoints[slot] {
                println!(
                    "{}",
                    t!(
                        "dbg.watch_list_line",
                        id = id,
                        label = &wp.label,
                        addr = format!("{:#x}", wp.addr),
                        len = wp.len,
                        val = format!("{:#x}", wp.last_value)
                    )
                );
            }
        }
    }

    fn delete_watchpoint(&mut self, id: u32) -> Result<()> {
        self.remove_watchpoint(id)?;
        println!("{}", t!("dbg.watch_deleted", id = id));
        Ok(())
    }

    fn remove_watchpoint(&mut self, id: u32) -> Result<()> {
        let slot = self
            .wp_ids
            .remove(&id)
            .ok_or_else(|| anyhow!("{}", t!("dbg.watch_not_found", id = id)))?;
        let scope = self.watchpoints[slot].take().and_then(|wp| wp.scope);
        if !self.exited {
            if let Some(tid) = self.current_tid {
                let _ = self.uninstall_watch_slot(tid, slot);
            }
            self.sync_watchpoints_in_other_threads();
        }
        if let Some(WatchScope { ret_addr, .. }) = scope {
            if !self.is_breakpoint_needed(ret_addr) {
                self.remove_breakpoint(ret_addr)?;
            }
        }
        Ok(())
    }

    /// `addr` のブレークポイントを、ユーザー・有効範囲の検出・リーク追跡の
    /// いずれかがまだ使っているかどうか。
    fn is_breakpoint_needed(&self, addr: u64) -> bool {
        self.bp_ids.values().any(|&a| a == addr)
            || self.is_watch_scope_end(addr)
            || self.leak.pending.contains_key(&addr)
            || self.leak.entries.contains_key(&addr)
    }

    /// フォーカス中のスレッドが関数から戻った直後で停止していれば、その
    /// 関数の変数のウォッチポイントを削除し、報告メッセージを返す。`int3`
    /// による停止なら `rip` を補正し、同じ位置で必要な他の処理(リーク追跡、
    /// ユーザーのブレークポイントの報告)もここで済ませる。
    fn expire_watchpoints(&mut self) -> Result<Vec<String>> {
        let pid = self.pid()?;
        if !self
            .watchpoints
            .iter()
            .flatten()
            .any(|wp| wp.scope.is_some())
        {
            return Ok(Vec::new());
        }
        let mut regs = registers::get_regs(pid)?;
        let bp_addr = regs.rip.wrapping_sub(1);
        let at_int3 = self.breakpoints.contains_key(&bp_addr) && is_int3_trap(pid);
        let addr = if at_int3 { bp_addr } else { regs.rip };
        let mut expired: Vec<(u32, String)> = self
            .wp_ids
            .iter()
            .filter_map(|(&id, &slot)| {
                let wp = self.watchpoints[slot].as_ref()?;
                let scope = wp.scope?;
                scope
                    .is_left(pid, addr, regs.rsp)
                    .then(|| (id, wp.label.clone()))
            })
            .collect();
        if expired.is_empty() {
            return Ok(Vec::new());
        }
        expired.sort_unstable();
        if at_int3 {
            regs.rip = addr;
            registers::set_regs(pid, &regs)?;
            if self.leak.enabled {
                self.handle_leak_breakpoint(addr)?;
            }
        }
        let mut messages = Vec::new();
        for (id, label) in expired {
            self.remove_watchpoint(id)?;
            messages.push(t!("dbg.watch_scope_ended", id = id, label = label).to_string());
        }
        // 条件を評価できない場合も、通常の停止と同じく停止として扱う。
        if self.bp_ids.values().any(|&a| a == addr)
            && self.breakpoint_condition_matches(addr).unwrap_or(true)
        {
            messages.push(
                t!(
                    "dbg.bp_hit",
                    addr = format!("{:#x}", addr),
                    sym = self.symbol_at(addr)
                )
                .to_string(),
            );
        }
        Ok(messages)
    }

    /// x86-64 の DR7 (デバッグ制御レジスタ) における `len` フィールドの符号化。
    fn dr7_len_bits(len: u8) -> u64 {
        match len {
            1 => 0b00,
            2 => 0b01,
            8 => 0b10,
            4 => 0b11,
            _ => unreachable!("呼び出し元 (add_watchpoint) でサイズを検証済み"),
        }
    }

    /// DR`slot` にアドレスを設定し、DR7 で有効化する(R/Wフィールドは書き込み
    /// 監視の `01` 固定)。
    pub(super) fn install_watch_slot(
        &self,
        pid: Pid,
        slot: usize,
        addr: u64,
        len: u8,
    ) -> Result<()> {
        // 前の設定の幅が残っていると、新しいアドレスが整列違反とみなされる。
        self.uninstall_watch_slot(pid, slot)?;
        registers::write_dr(pid, slot, addr)?;
        let mut dr7 = registers::read_dr(pid, 7)?;
        let field_shift = 16 + slot * 4;
        dr7 &= !(0b1111u64 << field_shift);
        dr7 |= (RW_WRITE | (Self::dr7_len_bits(len) << 2)) << field_shift;
        dr7 |= 1 << (slot * 2); // L{slot}: ローカル有効化
        registers::write_dr(pid, 7, dr7)?;
        Ok(())
    }

    /// DR7 の該当スロットのローカル有効化ビットを落として無効化し、幅も
    /// 整列の制約が無い1バイトに戻す(カーネルは、無効な枠のアドレスを
    /// 書き込むときにも、残っている幅で整列を検査する)。
    pub(super) fn uninstall_watch_slot(&self, pid: Pid, slot: usize) -> Result<()> {
        let mut dr7 = registers::read_dr(pid, 7)?;
        dr7 &= !(1 << (slot * 2));
        let field_shift = 16 + slot * 4;
        dr7 &= !(0b1111u64 << field_shift);
        dr7 |= RW_WRITE << field_shift;
        registers::write_dr(pid, 7, dr7)?;
        registers::write_dr(pid, slot, 0)?;
        Ok(())
    }

    /// 削除や再設定のときに停止が間に合わず、`tid` のデバッグレジスタに
    /// 古い設定が残っていて発火したのであれば、設定を直して `true` を返す
    /// (呼び出し元は報告せずに再開してよい)。有効なウォッチポイントの発火や
    /// シングルステップの完了も兼ねている場合は、設定だけを直す。
    pub(super) fn clear_stale_watch_hit(&self, tid: Pid) -> Result<bool> {
        const SINGLE_STEP: u64 = 1 << 14;
        let dr6 = registers::read_dr(tid, 6)?;
        let mut remaining = dr6;
        for (slot, wp) in self.watchpoints.iter().enumerate() {
            if dr6 & (1 << slot) == 0 {
                continue;
            }
            let installed = registers::read_dr(tid, slot)?;
            if wp.as_ref().is_some_and(|wp| wp.addr == installed) {
                continue;
            }
            self.uninstall_watch_slot(tid, slot)?;
            if let Some(wp) = wp {
                self.install_watch_slot(tid, slot, wp.addr, wp.len)?;
            }
            remaining &= !(1 << slot);
        }
        if remaining == dr6 {
            return Ok(false);
        }
        registers::write_dr(tid, 6, remaining)?;
        Ok(remaining & (0b1111 | SINGLE_STEP) == 0)
    }

    /// 直近の SIGTRAP がハードウェアウォッチポイントによるものかを DR6 で
    /// 調べる。該当すれば(旧値・新値を含む)報告メッセージを組み立てて
    /// 返し、`last_value` を更新したうえで DR6 をクリアする
    /// (古いステータスが次回の判定に残らないようにするため)。
    /// 関数から戻って有効範囲を抜けたウォッチポイントの削除も、停止として
    /// 報告する。どちらでもなければ `None`(呼び出し元は通常の SIGTRAP
    /// 処理を続ける)。
    pub(super) fn check_watchpoint_hit(&mut self) -> Result<Option<String>> {
        let pid = self.pid()?;
        let dr6 = registers::read_dr(pid, 6)?;
        if dr6 & 0b1111 == 0 {
            let messages = self.expire_watchpoints()?;
            return Ok((!messages.is_empty()).then(|| messages.join("\n")));
        }
        let mut messages = Vec::new();
        for slot in 0..4 {
            if dr6 & (1 << slot) == 0 {
                continue;
            }
            let id = self
                .wp_ids
                .iter()
                .find_map(|(&id, &s)| (s == slot).then_some(id));
            let Some(id) = id else { continue };
            let Some((addr, len, label, old_value, scope)) = self.watchpoints[slot]
                .as_ref()
                .map(|wp| (wp.addr, wp.len, wp.label.clone(), wp.last_value, wp.scope))
            else {
                continue;
            };
            if scope.is_some_and(|scope| scope.tid == pid && self.is_frame_overwritten(&scope)) {
                self.remove_watchpoint(id)?;
                messages.push(t!("dbg.watch_scope_ended", id = id, label = label).to_string());
                continue;
            }
            let bytes = self.read_mem(addr, len as usize)?;
            let new_value = bytes_to_u64(&bytes);
            if let Some(wp) = self.watchpoints[slot].as_mut() {
                wp.last_value = new_value;
            }
            messages.push(
                t!(
                    "dbg.watch_triggered",
                    id = id,
                    label = label,
                    addr = format!("{:#x}", addr),
                    old = format!("{:#x}", old_value),
                    new = format!("{:#x}", new_value)
                )
                .to_string(),
            );
        }
        registers::write_dr(pid, 6, 0)?;
        Ok(if messages.is_empty() {
            None
        } else {
            Some(messages.join("\n"))
        })
    }
}

/// DR7 の R/W フィールドのうち、書き込みだけを監視する設定。
const RW_WRITE: u64 = 0b01;

/// `tid` が `int3` の実行による SIGTRAP で停止しているかどうか
/// (シングルステップやウォッチポイントによるものと区別する)。
pub(super) fn is_int3_trap(tid: Pid) -> bool {
    const SI_KERNEL: i32 = 0x80;
    ptrace::getsiginfo(tid)
        .is_ok_and(|info| info.si_signo == libc::SIGTRAP && info.si_code == SI_KERNEL)
}

/// 1/2/4/8バイトの生バイト列(リトルエンディアン)を `u64` へゼロ拡張する。
/// ウォッチポイントの値表示(`watch`/`check_watchpoint_hit`)に使う。
fn bytes_to_u64(bytes: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    buf[..bytes.len()].copy_from_slice(bytes);
    u64::from_ne_bytes(buf)
}
