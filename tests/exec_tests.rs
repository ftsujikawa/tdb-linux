//! 実行制御 (REQ-EXEC-*) の結合テスト。テスト仕様書 1章 (TC-EXEC-*) 対応。

#[path = "support/mod.rs"]
mod support;

use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

/// TC-EXEC-01 / TC-EXEC-02: `run` でプロセスが起動し、`continue` で
/// ブレークポイントまで進んで前後7行のソース表示 (`>` マーカー付き) が出る。
#[test]
fn run_and_continue_hit_breakpoint_show_source_context() {
    let target = target_hello();
    let out = run_script(&target, &[], &["break add", "run", "continue", "quit"]);

    assert_contains(&out, "プロセスを起動しました");
    assert_contains(&out, "PIE");
    assert_contains(&out, "ブレークポイントで停止: 0x");
    assert_contains(&out, "<add>");
    assert_contains(&out, "hello.c:4");
    // 前後3行(計最大7行)、現在行に `>` マーカー。
    assert_contains(&out, "int add(int a, int b) {");
    assert_contains(&out, ">   4\t    int c = a + b;");
    assert_contains(&out, "    return c;");
}

/// TC-EXEC-03: `stepi` で1命令だけ進み、`rip` が変化する。
#[test]
fn stepi_advances_single_instruction() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &[
            "break add",
            "run",
            "continue",
            "info registers",
            "stepi",
            "info registers",
            "quit",
        ],
    );

    let rip_lines: Vec<&str> = out
        .lines()
        .filter(|l| l.trim_start().starts_with("rip "))
        .collect();
    assert_eq!(
        rip_lines.len(),
        2,
        "expected two 'rip' lines in info registers output\n{out}"
    );
    assert_ne!(
        rip_lines[0], rip_lines[1],
        "rip should change after stepi\n{out}"
    );
    assert_contains(&out, "停止 (SIGTRAP)");
}

/// TC-EXEC-04: `nexti` は `call` 命令をまたいで実行する。
/// `main` で停止後、`add` の呼び出しに到達するまで `nexti` を繰り返しても
/// `add` 内部のブレークポイントには decend しない(呼び出し先の
/// ユーザーブレークポイントを踏まない)ことを確認する。
#[test]
fn nexti_steps_over_call_without_entering_callee_breakpoint() {
    let target = target_struct();
    // main の先頭から10命令ぶん nexti する(while ループ内の add 呼び出しを
    // 含む)。add 側にもブレークポイントを置いておき、そちらで「ブレーク
    // ポイントで停止」と報告されないこと (nexti がまたいで進むこと) を見る。
    let mut cmds = vec!["break main", "break add", "run", "continue"];
    let nextis = vec!["nexti"; 40];
    cmds.extend(nextis.iter().map(|s| *s));
    cmds.push("quit");
    let out = run_script(&target, &[], &cmds);

    // main 停止は1回、add (関数の先頭 <add> ちょうど) での「ブレークポイント
    // で停止」表示は出ない(nexti は call をまたぐため、add の入口に一致する
    // ブレークポイント表示が現れないはず)。
    assert_contains(&out, "ブレークポイントで停止: 0x");
    assert_contains(&out, "<main>");
    assert_not_contains(&out, "<add+0x0>");
}

/// TC-EXEC-05: `step` はソース行単位でステップインする。
#[test]
fn step_advances_source_line_and_can_step_into_call() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &["break main", "run", "continue", "step", "step", "quit"],
    );

    assert_contains(&out, "target.c:19");
    assert_contains(&out, "target.c:20");
}

/// TC-EXEC-06: `next` はソース行単位でステップオーバーし、`call` を含む
/// 行でも呼び出し先には入らない。
#[test]
fn next_steps_over_call_at_source_level() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &[
            "break main",
            "run",
            "continue",
            "next",
            "next",
            "next",
            "next",
            "next",
            "next",
            "next",
            "quit",
        ],
    );

    // main 内の行 (19 -> 26 付近) を順に辿るはずで、add 内部の行 (13,14) は
    // 出てこない(next が call をまたいで進むため、add の中には入らない)。
    assert_not_contains(&out, "target.c:13");
    assert_not_contains(&out, "target.c:14");
    assert_contains(&out, "target.c:26");
}

/// TC-EXEC-07: `up` は呼び出し元まで実行を戻す。
#[test]
fn up_returns_to_caller_frame() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &["break add", "run", "continue", "up", "quit"],
    );

    assert_contains(&out, "<add>");
    assert_contains(&out, "<main>");
    assert_contains(&out, "target.c:30");
}

/// TC-EXEC-08: `kill` は実行中のプロセスを終了し、以後の操作はエラーになる。
#[test]
fn kill_terminates_process_and_blocks_further_continue() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &["break add", "run", "continue", "kill", "continue", "quit"],
    );

    assert_contains(&out, "プロセスを終了しました");
    assert_contains(&out, "プロセスは実行されていません");
}

/// TC-EXEC-09: tdb 自身への SIGINT はデバッグ対象へ転送され、tdb は
/// 終了せずにシグナル停止として報告する。
#[test]
fn sigint_is_forwarded_to_debuggee_and_reported() {
    let target = target_struct(); // main() は sleep(1) を含む無限ループ
    let mut session = Session::spawn(&target, &[]);
    session.send(&["run", "continue"]);
    // continue が無限ループに入るまで少し待ってから SIGINT を送る。
    session.wait_millis(400);
    session.interrupt();
    session.wait_millis(200);
    session.send(&["kill", "quit"]);
    let out = session.finish();

    assert_contains(&out, "シグナル SIGINT を受信して停止しました");
    assert_contains(&out, "プロセスを終了しました");
}

/// TC-EXEC-11 (異常系): tdb が SIGKILL で強制終了されても、デバッグ対象と
/// `fork(2)` 由来の子プロセスは取り残されずに終了する。
#[test]
fn debuggee_and_forked_child_die_when_tdb_is_killed() {
    let target = build_example("orphan_target", "orphan_target.c", &[]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&["run", "continue"]);
    let out = session.wait_for(" ready", Duration::from_secs(10));
    let pids = ["parent=", "child="].map(|key| {
        let rest = out.split(key).nth(1).expect("pid should be printed");
        let digits = rest.split_whitespace().next().unwrap();
        digits.parse::<i32>().unwrap()
    });
    assert!(pids.iter().all(|&pid| process_is_alive(pid)), "{out}");

    kill(Pid::from_raw(session.pid()), Signal::SIGKILL).unwrap();
    session.finish();

    let deadline = Instant::now() + Duration::from_secs(5);
    while pids.iter().any(|&pid| process_is_alive(pid)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    let survivors: Vec<i32> = pids.into_iter().filter(|&p| process_is_alive(p)).collect();
    // 失敗時にもテスト自身がプロセスを残さないようにする。
    for &pid in &survivors {
        let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
    }
    assert!(survivors.is_empty(), "orphaned processes: {survivors:?}");
}

/// ゾンビ(終了済みで回収待ち)は生存とみなさない。
fn process_is_alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit(") ").next()?.chars().next())
        .is_some_and(|state| !matches!(state, 'Z' | 'X'))
}

/// TC-EXEC-10 (異常系): 未起動状態での `continue` はクラッシュせず
/// エラーメッセージを表示して REPL を継続する。
#[test]
fn continue_before_run_reports_error_without_crashing() {
    let target = target_hello();
    let out = run_script(&target, &[], &["continue", "help", "quit"]);

    assert_contains(&out, "プロセスは実行されていません");
    // 後続の `help` が実行できている = REPL が継続していることの確認。
    assert_contains(&out, "run, r");
}

#[test]
fn source_step_resumes_at_the_next_line_after_a_library_call() {
    let target = build_example("break_target", "break_target.c", &["-no-pie"]);
    let out = run_script(
        &target,
        &[],
        &["break break_target.c:15", "run", "continue", "step", "quit"],
    );
    assert_contains(&out, ">  15");
    assert_contains(&out, ">  13");
    assert_count(&out, "ブレークポイントで停止:", 1);
    assert_not_contains(&out, "エラー:");
}

#[test]
fn source_step_and_next_report_a_watchpoint_before_advancing_the_line() {
    let target = build_example("break_target", "break_target.c", &["-no-pie"]);
    for command in ["step", "next"] {
        let out = run_script(
            &target,
            &[],
            &["break add", "run", "continue", "watch sum", command, "quit"],
        );
        assert_contains(&out, "ウォッチポイント 2 がトリガーされました: sum");
        assert_contains(&out, "新値 = 0x1");
        assert_not_contains(&out, "エラー:");
    }
}

#[test]
fn continue_reports_inferior_termination_by_signal() {
    let out = run_script(
        &coverage_target(),
        &["kill"],
        &["lang en", "run", "continue", "quit"],
    );
    assert_contains(&out, "Process terminated by signal SIGKILL");
    assert_not_contains(&out, "Error:");
}

fn execution_target() -> std::path::PathBuf {
    build_example("execution_target", "execution_target.c", &["-no-pie"])
}

fn instruction_address(target: &std::path::Path, symbol: &str) -> u64 {
    let output = std::process::Command::new("nm")
        .arg(target)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let symbols = String::from_utf8(output.stdout).unwrap();
    let address = symbols
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let address = fields.next()?;
            (fields.nth(1) == Some(symbol)).then_some(address)
        })
        .unwrap_or_else(|| panic!("missing instruction label {symbol}"));
    u64::from_str_radix(address, 16).unwrap()
}

#[test]
fn watchpoint_fires_while_stepping_over_the_current_breakpoint_instruction() {
    let target = execution_target();
    let address = instruction_address(&target, "store_value");
    let breakpoint = format!("break *{address:#x}");
    for command in ["continue", "stepi", "nexti"] {
        let out = run_script(
            &target,
            &[],
            &[
                "run",
                &breakpoint,
                "continue",
                "watch *$rdi 4",
                command,
                "x/4 $rdi",
                "delete 2",
                "continue",
                "quit",
            ],
        );
        assert_count(&out, "ブレークポイントで停止:", 1);
        assert_count(&out, "ウォッチポイント 2 がトリガーされました:", 1);
        assert_contains(&out, "旧値 = 0x0");
        assert_contains(&out, "新値 = 0x11");
        assert_contains(&out, ": 11 00 00 00");
        assert_contains(&out, "[プロセスは終了しました (code=0)]");
        assert_not_contains(&out, "エラー:");
    }
}

#[test]
fn nexti_stops_at_an_existing_breakpoint_after_an_indirect_call() {
    let target = execution_target();
    let caller_entry = instruction_address(&target, "call_store");
    let call = instruction_address(&target, "indirect_call");
    let after_call = instruction_address(&target, "after_indirect_call");
    let caller_breakpoint = format!("break *{caller_entry:#x}");
    let at_return = format!("break *{after_call:#x}");
    let out = run_script(
        &target,
        &[],
        &[
            "run",
            &caller_breakpoint,
            &at_return,
            "continue",
            "delete 1",
            "stepi",
            "stepi",
            "nexti",
            "info breakpoints",
            "print/x $rip",
            "continue",
            "quit",
        ],
    );
    assert_contains(&out, &format!("停止 (SIGTRAP): rip={call:#x}"));
    assert_contains(&out, &format!("ブレークポイントで停止: {after_call:#x}"));
    assert_contains(&out, &format!("2: {after_call:#x}"));
    assert_contains(&out, &format!("$rip = {after_call:#x}"));
    assert_contains(&out, "[プロセスは終了しました (code=0)]");
    assert_not_contains(&out, "エラー:");
}

#[test]
fn source_next_reports_a_breakpoint_reached_inside_an_indirect_call() {
    let target = execution_target();
    let call = instruction_address(&target, "indirect_call");
    let store = instruction_address(&target, "store_value");
    let at_call = format!("break *{call:#x}");
    let at_store = format!("break *{store:#x}");
    let out = run_script(
        &target,
        &[],
        &[
            "run",
            &at_call,
            &at_store,
            "continue",
            "next",
            "print/x $rip",
            "quit",
        ],
    );
    assert_contains(
        &out,
        &format!("ブレークポイントで停止: {store:#x} <store_value>"),
    );
    assert_contains(&out, &format!("$rip = {store:#x}"));
    assert_not_contains(&out, "エラー:");
}

#[test]
fn continue_reports_a_signaled_fork_child_and_waits_for_the_parent() {
    let out = run_script(
        &execution_target(),
        &["fork"],
        &["lang en", "run", "continue", "continue", "quit"],
    );
    let (before_exit, _) = out
        .split_once("Process exited (code=0)")
        .unwrap_or_else(|| panic!("missing parent exit\n{out}"));
    assert_contains(before_exit, "terminated by signal SIGKILL");
    assert_contains(before_exit, "Stopped after receiving signal SIGCHLD");
    assert_not_contains(&out, "Error:");
}

#[test]
fn next_reports_exit_when_the_call_never_returns() {
    let target = execution_target();
    let call = instruction_address(&target, "exit_call");
    let breakpoint = format!("break *{call:#x}");
    let out = run_script(
        &target,
        &["exit"],
        &[
            "lang en",
            "run",
            &breakpoint,
            "continue",
            "next",
            "print/d 7",
            "quit",
        ],
    );
    assert_contains(&out, &format!("Stopped at breakpoint: {call:#x}"));
    assert_count(&out, "Process exited (code=7)", 1);
    assert_contains(&out, "7 = 7");
    assert_not_contains(&out, "Error:");
}

#[test]
fn up_reports_missing_frame_pointer_and_missing_caller_address() {
    let target = execution_target();
    let store = instruction_address(&target, "store_value");
    let breakpoint = format!("break *{store:#x}");
    let out = run_script(
        &target,
        &[],
        &[
            "lang en",
            "run",
            &breakpoint,
            "continue",
            "set $rbp=0",
            "up",
            "set $rbp=$rdi",
            "up",
            "print/x $rip",
            "quit",
        ],
    );
    assert_contains(&out, "unable to obtain the frame pointer (rbp)");
    assert_contains(&out, "Cannot obtain the caller's address");
    assert_count(&out, "Error:", 2);
    assert_contains(&out, &format!("$rip = {store:#x}"));
}

#[test]
fn instruction_steps_at_a_call_breakpoint_stop_in_the_expected_frame() {
    let target = execution_target();
    let call = instruction_address(&target, "indirect_call");
    let callee = instruction_address(&target, "store_value");
    let return_address = instruction_address(&target, "after_indirect_call");
    let at_call = format!("break *{call:#x}");

    for (command, expected, value) in [
        ("stepi", callee, "00"),
        ("nexti", return_address, "11"),
        ("next", return_address, "11"),
    ] {
        let out = run_script(
            &target,
            &[],
            &[
                "run",
                &at_call,
                "continue",
                command,
                "print/x $rip",
                "x/4 $rdi",
                "quit",
            ],
        );
        assert_contains(&out, &format!("ブレークポイントで停止: {call:#x}"));
        assert_contains(&out, &format!("$rip = {expected:#x}"));
        assert_contains(&out, &format!(": {value} 00 00 00"));
        assert_not_contains(&out, "エラー:");
    }
}

#[test]
fn source_steps_at_a_call_line_enter_or_skip_the_callee() {
    let target = build_example("break_target", "break_target.c", &["-no-pie"]);
    for (command, expected, other) in [("step", ">   4", ">  15"), ("next", ">  15", ">   4")] {
        let out = run_script(
            &target,
            &[],
            &[
                "break break_target.c:14",
                "run",
                "continue",
                command,
                "quit",
            ],
        );
        assert_contains(&out, ">  14");
        assert_contains(&out, expected);
        assert_not_contains(&out, other);
        assert_not_contains(&out, "エラー:");
    }
}

#[test]
fn stepping_or_continuing_from_an_exit_instruction_reports_the_exit_once() {
    let target = execution_target();
    let address = instruction_address(&target, "exit_syscall");
    let breakpoint = format!("break *{address:#x}");
    for command in ["step", "next", "continue"] {
        let out = run_script(
            &target,
            &["syscall"],
            &[
                "lang en",
                "run",
                &breakpoint,
                "continue",
                command,
                "print/d 91",
                "quit",
            ],
        );
        assert_contains(&out, &format!("Stopped at breakpoint: {address:#x}"));
        assert_count(&out, "Process exited (code=9)", 1);
        assert_contains(&out, "91 = 91");
        assert_not_contains(&out, "Error:");
    }
}

#[test]
fn step_reports_exit_when_entering_a_function_without_dwarf_that_never_returns() {
    let line = include_str!("../examples/execution_target.c")
        .lines()
        .position(|line| line.contains("step into code without DWARF"))
        .expect("missing call-site marker")
        + 1;
    let breakpoint = format!("break execution_target.c:{line}");
    let out = run_script(
        &execution_target(),
        &["syscall"],
        &[
            "lang en",
            &breakpoint,
            "run",
            "continue",
            "step",
            "print/d 92",
            "quit",
        ],
    );
    assert_contains(&out, &format!("execution_target.c:{line}"));
    assert_count(&out, "Stopped at breakpoint:", 1);
    assert_count(&out, "Process exited (code=9)", 1);
    assert_contains(&out, "92 = 92");
    assert_not_contains(&out, "Error:");
}

#[test]
fn source_step_reports_a_fault_and_leaves_the_inferior_at_the_faulting_instruction() {
    let target = execution_target();
    let address = instruction_address(&target, "illegal_instruction");
    let breakpoint = format!("break *{address:#x}");
    for command in ["step", "next"] {
        let out = run_script(
            &target,
            &["illegal"],
            &[
                "lang en",
                "run",
                &breakpoint,
                "continue",
                command,
                "print/x $rip",
                "quit",
            ],
        );
        assert_contains(&out, "SIGILL");
        assert_contains(&out, &format!("$rip = {address:#x}"));
        assert_not_contains(&out, "Process exited");
        assert_not_contains(&out, "Error:");
    }
}

#[test]
fn source_steps_report_the_next_dwarf_line_when_the_source_file_is_missing() {
    let path_map = format!(
        "-fdebug-prefix-map={}=/tdb-test-source-unavailable",
        env!("CARGO_MANIFEST_DIR")
    );
    let target = build_example(
        "break_target_missing_source",
        "break_target.c",
        &["-no-pie", &path_map],
    );
    for command in ["step", "next"] {
        let out = run_script(
            &target,
            &[],
            &[
                "lang en",
                "break break_target.c:14",
                "run",
                "continue",
                command,
                "quit",
            ],
        );
        let line = if command == "step" { 4 } else { 15 };
        assert!(
            out.lines().any(|entry| {
                entry == format!("/tdb-test-source-unavailable/examples/break_target.c:{line}")
            }),
            "{out}"
        );
        assert_not_contains(&out, "Error:");
    }
}

#[test]
fn nexti_steps_over_memory_indirect_calls_with_each_displacement_width() {
    let target = execution_target();
    let addresses = [
        "call_sib",
        "call_disp8",
        "call_disp32",
        "call_rip_relative",
        "call_no_base",
        "memory_calls_end",
    ]
    .map(|label| instruction_address(&target, label));
    let breakpoint = format!("break *{:#x}", addresses[0]);
    let mut commands = vec!["lang en", "run", &breakpoint, "continue"];
    for _ in &addresses[1..] {
        commands.extend(["nexti", "print/x $rip"]);
    }
    commands.extend(["continue", "quit"]);

    let out = run_script(&target, &["memory"], &commands);
    let actual: Vec<_> = out
        .lines()
        .filter_map(|line| line.strip_prefix("$rip = 0x"))
        .map(|addr| u64::from_str_radix(addr, 16).unwrap())
        .collect();
    assert_eq!(actual, addresses[1..], "{out}");
    assert_contains(&out, "Process exited (code=0)");
    assert_not_contains(&out, "Error:");
}

#[test]
fn source_step_reports_signal_termination_inside_an_undebugged_function() {
    let stop = coverage_target_breakpoint("step into libc without DWARF");
    let out = run_script(
        &coverage_target(),
        &["kill"],
        &["lang en", &stop, "run", "continue", "step", "quit"],
    );

    assert_count(&out, "Stopped at breakpoint:", 1);
    assert_count(&out, "Process terminated by signal SIGKILL", 1);
    assert_not_contains(&out, "Error:");
}

#[test]
fn false_conditional_breakpoint_preserves_fault_and_exit_events() {
    let target = execution_target();
    for (symbol, argument, expected) in [
        ("illegal_instruction", "illegal", "SIGILL"),
        ("exit_syscall", "syscall", "Process exited (code=9)"),
    ] {
        let address = instruction_address(&target, symbol);
        let breakpoint = format!("break *{address:#x} if 0");
        let out = run_script(
            &target,
            &[argument],
            &["lang en", "run", &breakpoint, "continue", "quit"],
        );
        assert_contains(&out, expected);
        assert_not_contains(&out, "Stopped at breakpoint:");
        assert_not_contains(&out, "Error:");
    }
}

#[test]
fn nexti_stops_at_return_address_even_when_its_breakpoint_condition_is_false() {
    let target = execution_target();
    let call = instruction_address(&target, "indirect_call");
    let after = instruction_address(&target, "after_indirect_call");
    let first = format!("break *{call:#x}");
    let second = format!("break *{after:#x} if 0");
    let out = run_script(
        &target,
        &[],
        &[
            "lang en",
            "run",
            &first,
            &second,
            "continue",
            "nexti",
            "print/x $rip",
            "continue",
            "quit",
        ],
    );
    assert_contains(&out, &format!("$rip = {after:#x}"));
    assert_contains(&out, "Process exited (code=0)");
    assert_not_contains(&out, "Error:");
}

#[test]
fn false_condition_preserves_watchpoint_stop_while_stepping_over_breakpoint() {
    let target = execution_target();
    let store = instruction_address(&target, "store_value");
    let conditional = format!("break *{store:#x} if 0");
    let out = run_script(
        &target,
        &[],
        &[
            "lang en",
            "break call_store",
            "run",
            "continue",
            "watch *$rdi 4",
            &conditional,
            "continue",
            "print/d *$rdi",
            "quit",
        ],
    );
    assert_contains(&out, "Watchpoint 2");
    assert_contains(&out, "*$rdi = 17");
    assert_eq!(out.matches("Stopped at breakpoint:").count(), 1, "{out}");
    assert_not_contains(&out, "Error:");
}

fn step_target() -> std::path::PathBuf {
    build_example("step_target", "step_target.c", &[])
}

/// `step_target.c` で `marker` を含む行の番号を返す。
fn step_target_line(marker: &str) -> usize {
    include_str!("../examples/step_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .unwrap_or_else(|| panic!("missing marker {marker:?}"))
        + 1
}

/// TC-EXEC-12: `step` で進んだ先の行にブレークポイントがあっても、その行で
/// 1回だけ停止し、そこから正しく実行を再開できる。
#[test]
fn step_onto_line_with_breakpoint_stops_once_and_resumes() {
    let line = step_target_line("int first = twice(1);");
    let out = run_script(
        &step_target(),
        &[],
        &[
            "break main",
            &format!("break step_target.c:{line}"),
            "run",
            "continue",
            "step",
            "print first",
            "continue",
            "quit",
        ],
    );
    // `main` と `step` で進んだ先の行の2回。`continue` で同じブレーク
    // ポイントが再び報告されることはない。
    assert_count(&out, "ブレークポイントで停止:", 2);
    let after_step = out.split("ブレークポイントで停止:").nth(2).unwrap();
    assert_contains(after_step, &format!("step_target.c:{line}"));
    assert_contains(&out, "first = ");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-EXEC-13: デバッグ情報の無い関数 (`qsort`) を `step` で通過する途中に
/// コールバック内のブレークポイントへ到達したら、そこで停止する。
#[test]
fn step_through_library_stops_at_breakpoint_in_callback() {
    let call = step_target_line("/* calls back */");
    let callback = step_target_line("/* callback body */");
    let out = run_script(
        &step_target(),
        &[],
        &[
            &format!("break step_target.c:{call}"),
            "break compare",
            "run",
            "continue",
            "step",
            "backtrace",
            "continue",
            "quit",
        ],
    );
    assert_count(&out, "ブレークポイントで停止:", 2);
    assert_contains(&out, &format!("step_target.c:{callback}"));
    assert_contains(&out, "in compare+0x");
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_not_contains(&out, "SIGSEGV");
}

/// 行の途中の命令に置いたブレークポイントで `command` が停止することを
/// 確認する。
fn assert_stops_at_mid_line_breakpoint(command: &str) {
    let mut session = Session::spawn(&step_target(), &[]);
    session.send(&["break twice", "run", "continue", "stepi", "stepi"]);
    let start = session.sync().len();
    session.send(&["print/x $rip"]);
    let printed = session.sync()[start..].to_string();
    let address = printed
        .lines()
        .find_map(|l| l.strip_prefix("$rip = "))
        .unwrap_or_else(|| panic!("missing $rip\n{printed}"))
        .trim()
        .to_string();

    // 2回目の呼び出しの先頭で止め、そこから行の途中のアドレスへ進める。
    session.send(&[&format!("break *{address}"), "continue"]);
    let start = session.sync().len();
    session.send(&[command, "print/x $rip", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(&out, "ブレークポイントで停止:");
    assert_contains(&out, &format!("$rip = {address}"));
}

/// TC-EXEC-14: `step` は、同じ行の途中にあるブレークポイントで停止する。
#[test]
fn step_stops_at_breakpoint_in_middle_of_line() {
    assert_stops_at_mid_line_breakpoint("step");
}

/// TC-EXEC-14: `next` は、同じ行の途中にあるブレークポイントで停止する。
#[test]
fn next_stops_at_breakpoint_in_middle_of_line() {
    assert_stops_at_mid_line_breakpoint("next");
}

/// TC-EXEC-14 の比較対象: `continue` では同じブレークポイントで停止する。
#[test]
fn continue_stops_at_breakpoint_in_middle_of_line() {
    assert_stops_at_mid_line_breakpoint("continue");
}

/// TC-EXEC-15: 条件が成立しない条件付きブレークポイントでは、`step`/`next`
/// の途中でも停止しない。
#[test]
fn line_steps_skip_mid_line_breakpoint_with_false_condition() {
    for command in ["step", "next"] {
        let mut session = Session::spawn(&step_target(), &[]);
        session.send(&["break twice", "run", "continue", "stepi", "stepi"]);
        let start = session.sync().len();
        session.send(&["print/x $rip"]);
        let printed = session.sync()[start..].to_string();
        let address = printed
            .lines()
            .find_map(|l| l.strip_prefix("$rip = "))
            .unwrap_or_else(|| panic!("missing $rip\n{printed}"))
            .trim()
            .to_string();
        session.send(&[&format!("break *{address} if v == 100"), "continue"]);
        let start = session.sync().len();
        session.send(&[command, "quit"]);
        let out = session.finish()[start..].to_string();
        assert_not_contains(&out, "ブレークポイントで停止:");
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "step_target.c:");
    }
}

/// `tail_call_target.c` で `marker` を含む行を `ファイル:行` の形で返す。
fn tail_call_location(marker: &str) -> String {
    let line = include_str!("../examples/tail_call_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .unwrap_or_else(|| panic!("missing marker {marker:?}"))
        + 1;
    format!("tail_call_target.c:{line}")
}

/// `tail_call_target` を引数 `args` で起動し、`entry` を含む行から `step` で
/// 末尾呼び出しだけの関数へ入って、`tail` を含む行で停止した状態にする。
fn stop_at_tail_call(args: &[&str], entry: &str, tail: &str) -> Session {
    let mut session = Session::spawn(
        &build_example("tail_call_target", "tail_call_target.c", &[]),
        args,
    );
    session.send(&[
        &format!("break {}", tail_call_location(entry)),
        "run",
        "continue",
        "step",
    ]);
    // 関数の先頭行で止まった場合は、`jmp` のある行まで進める。
    let tail_line = format!("{}\n", tail_call_location(tail));
    if !session.sync().contains(&tail_line) {
        session.send(&["step"]);
    }
    assert_contains(&session.sync(), &tail_line);
    session
}

/// TC-EXEC-16: `next` が末尾呼び出し (`jmp`) でデバッグ情報の無い関数に
/// 入った場合、その関数を最後まで実行し、呼び出し元の次の行で停止する。
#[test]
fn next_through_tail_call_returns_to_caller() {
    let mut session = stop_at_tail_call(&[], "/* enters tail_sort */", "/* tail call */");
    let start = session.sync().len();
    session.send(&["next", "print values[0]", "backtrace", "continue", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(
        &out,
        &format!("{}\n", tail_call_location("/* after tail call */")),
    );
    // `qsort` が完了してから止まっている。
    assert_contains(&out, "values[0] = 1");
    assert_contains(&out, "in main+0x");
    assert_not_contains(&out, "ブレークポイントで停止:");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-EXEC-17: TC-EXEC-16 の途中で、コールバック内のブレークポイントに
/// 到達したら、そこで停止する。
#[test]
fn next_through_tail_call_stops_at_breakpoint_in_callback() {
    let mut session = stop_at_tail_call(&[], "/* enters tail_sort */", "/* tail call */");
    let start = session.sync().len();
    session.send(&["break compare", "next", "backtrace", "continue", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_count(&out, "ブレークポイントで停止:", 1);
    assert_contains(
        &out,
        &format!("{}\n", tail_call_location("/* callback body */")),
    );
    assert_contains(&out, "in compare+0x");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-EXEC-18: `next` で入ったデバッグ情報の無い関数の中でプロセスが
/// 終了した場合、終了を報告して REPL を継続する。
#[test]
fn next_reports_exit_inside_tail_called_function() {
    let mut session = stop_at_tail_call(&["exit"], "/* enters tail_exit */", "/* tail exit */");
    let start = session.sync().len();
    session.send(&["next", "lang en", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_count(&out, "プロセスは終了しました (code=7)", 1);
    assert_not_contains(&out, "エラー:");
    assert_contains(&out, "Language switched to 'en'");
}

/// TC-EXEC-19 (異常系): どのコマンドでプロセスが終了しても、以後のコマンドは
/// `continue` で終了した場合と同じ「実行されていない」エラーになり、
/// `run` で再起動できる。
#[test]
fn commands_after_exit_report_not_running_for_every_exit_path() {
    let target = execution_target();
    for command in ["continue", "step", "next", "stepi", "nexti"] {
        // 引数 `s` では、数命令で `exit` システムコールに達する。
        let mut session = Session::spawn(&target, &["s"]);
        session.send(&["break exit_by_syscall", "run", "continue"]);
        let mut attempts = 0;
        while !session.sync().contains("プロセスは終了しました (code=9)") {
            assert!(attempts < 5, "{command} should reach the exit");
            attempts += 1;
            session.send(&[command]);
        }

        let start = session.sync().len();
        let commands = [
            "continue",
            "step",
            "next",
            "stepi",
            "nexti",
            "up",
            "backtrace",
            "print $rip",
            "info registers",
            "info threads",
        ];
        session.send(&commands);
        let after_exit = session.sync()[start..].to_string();
        assert_count(&after_exit, "プロセスは実行されていません", commands.len());
        assert_not_contains(&after_exit, "ESRCH");

        let start = session.sync().len();
        session.send(&["run", "print $rip", "quit"]);
        let restarted = session.finish()[start..].to_string();
        assert_contains(&restarted, "プロセスを起動しました");
        assert_contains(&restarted, "$rip = 0x");
    }
}

/// `target` を `breakpoint` で止め、関数の最後の行から `command` で
/// デバッグ情報の無い呼び出し元へ戻ったときの出力と、続けて実行した
/// 結果を確認する。
fn assert_line_step_stops_in_undebugged_caller(target: &Path, breakpoint: &str, command: &str) {
    let mut session = Session::spawn(target, &[]);
    session.send(&[&format!("break {breakpoint}"), "run", "continue"]);
    let start = session.sync().len();
    // 1回目で呼び出し元に戻って止まり、2回目以降もエラーにならない。
    session.send(&[command, "backtrace", command, "info threads"]);
    let stepped = session.sync()[start..].to_string();
    assert_not_contains(&stepped, "エラー: failed");
    assert_not_contains(&stepped, "プロセスは終了しました");
    assert_contains(&stepped, "#0  0x");
    assert!(
        stepped
            .lines()
            .find(|l| l.starts_with("#0 "))
            .is_some_and(|l| l.ends_with("in ??")),
        "should stop in the caller without debug info\n{stepped}"
    );

    let start = session.sync().len();
    session.send(&["delete 1"]);
    session.send(&["continue", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-EXEC-20: 関数の最後の行で `step`/`next` し、デバッグ情報の無い
/// 呼び出し元(libc)へ戻った場合は、そこで停止する。
#[test]
fn line_steps_off_function_end_stop_in_undebugged_caller() {
    let main_end = include_str!("../examples/step_target.c").lines().count();
    let callback_end = step_target_line("/* callback body */") + 1;
    for command in ["step", "next"] {
        for line in [main_end, callback_end] {
            assert_line_step_stops_in_undebugged_caller(
                &step_target(),
                &format!("step_target.c:{line}"),
                command,
            );
        }
    }
}

/// TC-EXEC-21: `run` 直後(動的リンカの先頭)で `step`/`next` しても
/// エラーにならず、続けて実行できる。
#[test]
fn line_steps_right_after_run_do_not_fail() {
    for command in ["step", "next"] {
        let out = run_script(
            &step_target(),
            &[],
            &["run", command, command, "continue", "quit"],
        );
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "プロセスは終了しました (code=0)");
    }
}

/// TC-EXEC-22: 実行ファイルが見つからず `run` に失敗しても、実行中とは
/// みなされず、`kill` しなくても再実行できる。ブレークポイントも残る。
#[test]
fn failed_run_can_be_retried_without_kill() {
    let fixture = build_example("break_target_no_pie", "break_target.c", &["-no-pie"]);
    let target = fixture.with_file_name(format!("rerun_target-{}", std::process::id()));
    let moved = target.with_extension("moved");
    let _ = std::fs::remove_file(&target);
    std::fs::hard_link(&fixture, &target).unwrap();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break add"]);
    let mut done = session.sync().len();

    // 最初の起動でも、一度実行した後の再起動でも同じように回復する。
    for _ in 0..2 {
        std::fs::rename(&target, &moved).unwrap();
        session.send(&["run", "run", "continue", "info threads"]);
        let out = session.sync();
        std::fs::rename(&moved, &target).unwrap();
        let failed = &out[done..];
        assert_count(failed, "エラー: 予期しない初回停止状態: Exited(", 2);
        assert_count(failed, "エラー: プロセスは実行されていません", 2);
        assert_not_contains(failed, "既にプロセスは実行中です");
        done = out.len();

        session.send(&["run", "continue", "continue", "continue", "continue"]);
        let out = session.sync();
        let retried = &out[done..];
        assert_count(retried, "ブレークポイントで停止:", 3);
        assert_contains(retried, "プロセスは終了しました (code=0)");
        assert_not_contains(retried, "エラー:");
        done = out.len();
    }
    session.send(&["quit"]);
    session.finish();
    std::fs::remove_file(&target).unwrap();
}

/// `source` の `marker` がある行番号。
fn marker_line(source: &str, marker: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1
}

/// `recursion_target.c` を起動し、`marker` の行で `condition` が成立した
/// ところで停止する。使ったブレークポイントは削除しておく。
fn stop_in_recursion(marker: &str, condition: &str) -> Session {
    let target = build_example("recursion_target", "recursion_target.c", &[]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&[
        &format!("break {} if {condition}", recursion_line(marker)),
        "run",
        "continue",
        "delete 1",
    ]);
    assert_contains(&session.sync(), "ブレークポイントで停止:");
    session
}

fn recursion_line(marker: &str) -> String {
    let source = include_str!("../examples/recursion_target.c");
    format!("recursion_target.c:{}", marker_line(source, marker))
}

/// コマンドを実行し、その間の出力だけを返す。
fn output_of(session: &mut Session, commands: &[&str]) -> String {
    let start = session.sync().len();
    session.send(commands);
    session.sync()[start..].to_string()
}

/// TC-EXEC-23: 再帰呼び出しを `next`/`nexti` でまたぐと、奥の呼び出しが
/// 同じアドレスへ戻っても停止せず、元の呼び出しに戻って停止する。
#[test]
fn stepping_over_a_recursive_call_stops_in_the_same_frame() {
    let mut session = stop_in_recursion("/* recursive call */", "n == 3");
    let out = output_of(&mut session, &["next", "print n", "print result"]);
    assert_contains(&out, &recursion_line("/* after recursive call */"));
    assert_contains(&out, "\nn = 3\n");
    assert_contains(&out, "\nresult = 3\n");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();

    let mut session = stop_in_recursion("/* recursive call */", "n == 3");
    let mut returned = false;
    for _ in 0..10 {
        let out = output_of(&mut session, &["nexti", "print n", "print result"]);
        assert_contains(&out, "\nn = 3\n");
        returned = out.contains("\nresult = 3\n");
        if returned {
            break;
        }
    }
    assert!(returned, "nexti never returned from the call");
    session.send(&["quit"]);
    assert_not_contains(&session.finish(), "エラー:");
}

/// TC-EXEC-24: 再帰の途中で `up` すると、奥の呼び出しから戻った時点では
/// なく、直接の呼び出し元に戻って停止する。
#[test]
fn up_from_a_recursive_call_stops_in_its_direct_caller() {
    let mut session = stop_in_recursion("/* countdown body */", "n == 2");
    let out = output_of(&mut session, &["up", "print n", "up", "print total"]);
    assert_contains(&out, "\nn = 3\n");
    assert_contains(&out, &recursion_line("int total = countdown(3);"));
    let out = output_of(&mut session, &["next", "print total"]);
    assert_contains(&out, "\ntotal = 6\n");
    session.send(&["quit"]);
    assert_not_contains(&session.finish(), "エラー:");
}

/// TC-EXEC-25: ライブラリ関数のコールバックが、同じ場所から同じライブラリ
/// 関数を呼び出していても、`step`/`next` は元の呼び出しに戻って停止する。
#[test]
fn stepping_over_a_reentrant_library_call_stops_in_the_same_frame() {
    for command in ["step", "next"] {
        let mut session = stop_in_recursion("/* library call */", "depth == 2");
        let out = output_of(&mut session, &[command, "print depth"]);
        assert_contains(&out, &recursion_line("/* after library call */"));
        assert_contains(&out, "\ndepth = 2\n");
        let out = output_of(&mut session, &["continue"]);
        assert_contains(&out, "プロセスは終了しました (code=0)");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-EXEC-26: `next` でまたいだ呼び出しの中にユーザーのブレークポイントが
/// あれば停止し、条件が成立しなければ通り過ぎる。
#[test]
fn next_over_a_recursive_call_honors_breakpoint_conditions() {
    let after = recursion_line("/* after recursive call */");
    for (condition, stopped_n, hits) in [("", 0, 1), (" if n == 1", 1, 1), (" if n == 9", 3, 0)] {
        let mut session = stop_in_recursion("/* recursive call */", "n == 3");
        let install = format!("break {after}{condition}");
        let out = output_of(&mut session, &[&install, "next", "print n"]);
        assert_count(&out, "ブレークポイントで停止:", hits);
        assert_contains(&out, &format!("\nn = {stopped_n}\n"));
        assert_contains(&out, &after);
        session.send(&["quit"]);
        assert_not_contains(&session.finish(), "エラー:");
    }
}

/// TC-EXEC-27: `nexti` で待っている間に別のスレッドが同じ戻り先を通っても、
/// 停止もフォーカスの移動もしない。
#[test]
fn nexti_ignores_other_threads_returning_to_the_same_address() {
    let source = include_str!("../examples/scope_target.c");
    let target = build_example("scope_target", "scope_target.c", &["-pthread"]);
    let mut session = Session::spawn(&target, &["threads"]);
    let line = marker_line(source, "        visit(id);");
    session.send(&[
        &format!("break scope_target.c:{line} if id == 1"),
        "run",
        "continue",
    ]);
    let mut finished = false;
    for _ in 0..10 {
        let out = output_of(&mut session, &["nexti", "print id"]);
        assert_contains(&out, "\nid = 1\n");
        // もう片方のスレッドが戻り先を5回通るまで、この呼び出しは戻らない。
        finished = out.contains("ブレークポイントで停止:");
        if finished {
            break;
        }
    }
    assert!(finished, "nexti never returned from the call");
    let out = output_of(&mut session, &["print id"]);
    assert_contains(&out, "id = 1\n");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-EXEC-28: ライブラリ関数の呼び出しを `step`/`next` で通り過ぎたとき、
/// 次の行が1命令だけでも飛ばさずに停止する。
#[test]
fn stepping_past_a_library_call_does_not_skip_a_single_instruction_line() {
    for command in ["step", "next"] {
        let mut session = stop_in_recursion("/* library call */", "depth == 0");
        let after = marker_line(
            include_str!("../examples/recursion_target.c"),
            "/* after library call */",
        );
        for line in [after, after + 1] {
            let out = output_of(&mut session, &[command]);
            assert_contains(&out, &format!("recursion_target.c:{line}\n"));
        }
        session.send(&["quit"]);
        assert_not_contains(&session.finish(), "エラー:");
    }
}

/// TC-EXEC-29: ライブラリ関数のコールバックでウォッチポイントが発火したら、
/// `step`/`next` はその場で報告する。
#[test]
fn stepping_past_a_library_call_reports_a_watchpoint_hit_in_its_callback() {
    for command in ["step", "next"] {
        let mut session = stop_in_recursion("/* library call */", "depth == 2");
        let out = output_of(&mut session, &["watch level", command, "print depth"]);
        assert_contains(&out, "がトリガーされました: level");
        assert_contains(&out, "旧値 = 0x2\n  新値 = 0x1\n");
        assert_contains(&out, "\ndepth = 1\n");
        session.send(&["quit"]);
        assert_not_contains(&session.finish(), "エラー:");
    }
}

/// TC-EXEC-30: `step`/`next`/`stepi`/`nexti` の途中でプロセスがシグナルで
/// 強制終了しても、終了として1回だけ報告し、再実行できる。
#[test]
fn stepping_commands_report_a_kill_and_allow_a_rerun() {
    let target = execution_target();
    let line = marker_line(
        include_str!("../examples/execution_target.c"),
        "/* killed by SIGKILL */",
    );
    let at_line = format!("break execution_target.c:{line}");
    let at_syscall = format!("break *{:#x}", instruction_address(&target, "kill_syscall"));
    for (command, breakpoint) in [
        ("step", &at_line),
        ("next", &at_line),
        ("stepi", &at_syscall),
        ("nexti", &at_syscall),
    ] {
        let mut session = Session::spawn(&target, &["kill"]);
        session.send(&["run", breakpoint]);
        // 1回目の一時ブレークポイントなどが残っていれば、2回目の結果が変わる。
        for _ in 0..2 {
            let out = output_of(&mut session, &["continue", command]);
            assert_count(&out, "ブレークポイントで停止:", 1);
            assert_count(&out, "[プロセスはシグナル SIGKILL で終了しました]", 1);
            assert_not_contains(&out, "エラー:");

            let out = output_of(&mut session, &["info threads", command]);
            assert_count(&out, "プロセスは実行されていません", 2);
            assert_not_contains(&out, "ESRCH");

            let out = output_of(&mut session, &["info breakpoints", "run"]);
            // 一覧に残るのは、ユーザーが設定した1件だけ。
            assert_count(&out, "(未実行)", 1);
            assert_contains(&out, "プロセスを起動しました");
        }
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-EXEC-31: ブレークポイントを設定した命令そのものでプロセスが強制終了
/// しても、`continue`/`up` は終了を報告し、再実行できる。
#[test]
fn continue_reports_a_kill_by_the_instruction_under_a_breakpoint() {
    let target = execution_target();
    let breakpoint = format!("break *{:#x}", instruction_address(&target, "kill_syscall"));
    for command in ["continue", "up"] {
        let mut session = Session::spawn(&target, &["kill"]);
        session.send(&["run", &breakpoint]);
        for _ in 0..2 {
            let out = output_of(&mut session, &["continue", command, "info threads", "run"]);
            assert_count(&out, "ブレークポイントで停止:", 1);
            assert_count(&out, "[プロセスはシグナル SIGKILL で終了しました]", 1);
            assert_count(&out, "エラー: プロセスは実行されていません", 1);
            assert_count(&out, "エラー:", 1);
            assert_contains(&out, "プロセスを起動しました");
        }
        session.send(&["quit"]);
        session.finish();
    }
}

fn termination_target() -> std::path::PathBuf {
    build_example("termination_target", "termination_target.c", &["-pthread"])
}

/// `ready` で停止させ、終了の報告 `expected` が表示されるまで待つ。
fn stop_in_ready_until(session: &mut Session, expected: &str) -> String {
    session.send(&["break ready", "run", "continue"]);
    let start = session.sync().len();
    assert_contains(&session.sync(), "<ready>");
    wait_for_termination(session, start, expected)
}

/// 無害なコマンドを繰り返し、出力の `start` 以降に `expected` が1回だけ
/// 表示されるのを確かめて、その間の出力を返す。
fn wait_for_termination(session: &mut Session, start: usize, expected: &str) -> String {
    for _ in 0..200 {
        // `sync` 自体も、終了を検出するコマンドを1つ実行する。
        let out = session.sync()[start..].to_string();
        if out.contains(expected) {
            let out = session.sync()[start..].to_string();
            assert_count(&out, expected, 1);
            return out;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{expected:?} was not reported\n{}", session.sync());
}

/// TC-EXEC-32: 停止している間に外部から強制終了されたら、次のコマンドの前に
/// 終了を1回だけ報告し、`kill` しなくても再実行できる。
#[test]
fn external_kill_while_stopped_is_reported_before_the_next_command() {
    let mut session = Session::spawn(&execution_target(), &["kill"]);
    session.send(&["run"]);
    for _ in 0..2 {
        let out = session.sync();
        let pid = out.rsplit_once("(pid=").expect("pid should be shown").1;
        let pid: i32 = pid.split(',').next().unwrap().parse().unwrap();
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        wait_for_termination(
            &mut session,
            out.len(),
            "[プロセスはシグナル SIGKILL で終了しました]",
        );

        let out = output_of(&mut session, &["step", "continue", "print $rip", "run"]);
        assert_count(&out, "エラー: プロセスは実行されていません", 3);
        assert_count(&out, "エラー:", 3);
        assert_not_contains(&out, "で終了しました");
        assert_contains(&out, "プロセスを起動しました");
    }
    session.send(&["quit"]);
    session.finish();
}

/// TC-EXEC-33: メインスレッドが停止している間に、別のスレッドがプロセスを
/// 終了させた場合も、終了コードやシグナルを報告する。
#[test]
fn termination_by_another_thread_while_stopped_is_reported() {
    for (mode, expected) in [
        ("other-exit", "[プロセスは終了しました (code=5)]"),
        ("other-kill", "[プロセスはシグナル SIGKILL で終了しました]"),
    ] {
        let mut session = Session::spawn(&termination_target(), &[mode]);
        stop_in_ready_until(&mut session, expected);
        let out = output_of(&mut session, &["next", "run", "continue"]);
        assert_count(&out, "エラー: プロセスは実行されていません", 1);
        assert_count(&out, "エラー:", 1);
        assert_contains(&out, "<ready>");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-EXEC-34: 他のスレッドが残っていても、メインスレッドの `step`/`next` で
/// プロセスが終了したときに固まらない。
#[test]
fn stepping_does_not_hang_when_a_multithreaded_process_ends() {
    let line = marker_line(
        include_str!("../examples/termination_target.c"),
        "/* ends with other threads */",
    );
    for (mode, expected) in [
        ("main-exit", "[プロセスは終了しました (code=5)]"),
        ("main-kill", "[プロセスはシグナル SIGKILL で終了しました]"),
    ] {
        let mut session = Session::spawn(&termination_target(), &[mode]);
        session.send(&[&format!("break termination_target.c:{line}"), "run"]);
        let out = output_of(&mut session, &["continue", "next", "info threads", "run"]);
        assert_count(&out, "ブレークポイントで停止:", 1);
        assert_count(&out, expected, 1);
        assert_count(&out, "エラー: プロセスは実行されていません", 1);
        assert_contains(&out, "プロセスを起動しました");
        // `step` は `end_process` に入り、その中で終了する。
        let out = output_of(&mut session, &["continue", "step", "step", "step", "step"]);
        assert_count(&out, expected, 1);
        assert_not_contains(&out, "ESRCH");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-EXEC-35: `fork` した片方が停止中に終了しても、残りのプロセスに
/// フォーカスを移し、`continue` で最後まで実行できる。
#[test]
fn termination_of_one_forked_process_moves_the_focus_to_the_other() {
    for (mode, expected) in [
        ("child", "[子プロセス (pid="),
        ("parent", "[プロセスはシグナル SIGKILL で終了しました]"),
    ] {
        let mut session = Session::spawn(&termination_target(), &[mode]);
        let out = stop_in_ready_until(&mut session, expected);
        assert_contains(&out, "SIGKILL で終了しました]");
        assert_contains(&out, "に切り替えました");
        // 子の終了を知らせる SIGCHLD で停止することがある。
        session.send(&["continue", "continue"]);
        session.wait_for("プロセスは終了しました (code=8)", Duration::from_secs(10));
        session.send(&["quit"]);
        assert_not_contains(&session.finish(), "ESRCH");
    }
}

const EXEC_REPLACED: &str = "exec で別のプログラムに置き換わりました";

/// `exec_target` と、置き換えるプログラム `exec_child` を用意する。
fn exec_fixtures() -> (std::path::PathBuf, String) {
    let target = build_example("exec_target", "exec_target.c", &[]);
    let child = build_example("exec_child", "exec_child.c", &[]);
    (target, child.display().to_string())
}

fn exec_line(marker: &str) -> usize {
    include_str!("../examples/exec_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1
}

/// TC-EXEC-49: `fork` した子が `exec` で別のプログラムになっても、子にデバッグ
/// 対象のブレークポイントは入らず、報告して追跡を外す。親のブレークポイントは
/// 従来どおり止まり、終了コードは子の結果を含む。
#[test]
fn exec_of_a_forked_child_is_reported_and_detached() {
    let (target, child) = exec_fixtures();
    let breakpoint = format!("break exec_target.c:{}", exec_line("helper line"));
    let mut script = vec![breakpoint.as_str(), "run"];
    script.extend(["continue"; 10]);
    let out = run_script(&target, &[&child], &script);
    assert_count(&out, EXEC_REPLACED, 1);
    assert_count(&out, "ブレークポイントで停止:", 3);
    // 置き換わった子の終了も、従来どおり報告する(終了コードは exec_child の 6)。
    assert_contains(&out, "子プロセス (pid=");
    assert_contains(&out, "が終了しました (code=6)");
    assert_contains(&out, "プロセスは終了しました (code=10)");
    assert_not_contains(&out, "停止 (SIGTRAP)");
    assert_not_contains(&out, "予期しない wait 状態");
}

/// TC-EXEC-50: 追跡中のプログラム自身が `exec` すると、追跡を終えて報告する。
/// ブレークポイントは止まらず、`run` で再実行できる。
#[test]
fn exec_of_the_debugged_program_ends_tracing_and_allows_rerun() {
    let (target, child) = exec_fixtures();
    let breakpoint = format!("break exec_target.c:{}", exec_line("helper line"));
    let out = run_script(
        &target,
        &[&child, "self"],
        &[
            &breakpoint,
            "run",
            "continue",
            "info threads",
            "run",
            "continue",
            "quit",
        ],
    );
    assert_count(&out, EXEC_REPLACED, 2);
    assert_count(&out, "プロセスを起動しました", 2);
    assert_not_contains(&out, "ブレークポイントで停止:");
    assert_not_contains(&out, "停止 (SIGTRAP)");
    // 追跡を終えた後の `info threads` だけがエラーになる。再実行後は何も起きない。
    assert_count(&out, "エラー: プロセスは実行されていません", 1);
}

/// TC-EXEC-51: `fork` の行から `next` で進め、子が `exec` して終了するまで
/// 待っても、固まらず、予期しない停止を表示しない。
#[test]
fn next_over_fork_and_exec_keeps_stepping() {
    let (target, child) = exec_fixtures();
    let breakpoint = format!("break exec_target.c:{}", exec_line("fork line"));
    let mut script = vec![breakpoint.as_str(), "run", "continue"];
    script.extend(["next"; 6]);
    script.extend(["continue"; 6]);
    let out = run_script(&target, &[&child], &script);
    assert_count(&out, EXEC_REPLACED, 1);
    assert_contains(&out, &format!("exec_target.c:{}\n", exec_line("wait line")));
    assert_contains(&out, "プロセスは終了しました (code=10)");
    assert_not_contains(&out, "予期しない wait 状態");
    assert_not_contains(&out, "停止 (SIGTRAP)");
}
