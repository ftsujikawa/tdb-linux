//! ブレークポイント (REQ-BP-*) の結合テスト。テスト仕様書 2章 (TC-BP-*) 対応。

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;
use support::*;

/// TC-BP-01: `break <func>` は関数シンボルの先頭ではなく、プロローグ
/// 通過後の位置に設置される。
#[test]
fn break_by_function_name_skips_prologue() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &["run", "break add", "info breakpoints", "quit"],
    );

    assert_contains(&out, "ブレークポイント 1 を add (0x");
    // 一覧表示ではオフセット付き <add+0x...> になる(先頭に一致しない)。
    assert_contains(&out, "<add+0x");
}

/// TC-BP-02: `break <file>:<line>` でファイル名:行番号を指定できる。
#[test]
fn break_by_file_and_line() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &["run", "break hello.c:4", "info breakpoints", "quit"],
    );

    // 設置メッセージのラベルは DWARF 側で解決した(フルパスの)ファイル名:
    // 行番号になる(ユーザーが入力した短縮名そのままではない)。
    assert_contains(&out, "ブレークポイント 1 を ");
    assert_contains(&out, "hello.c:4 (0x");
    assert_contains(&out, "at ");
    assert_contains(&out, "hello.c:4");
}

/// TC-BP-04: 未起動時の `break` は保留され、`run` 時に解決される。
#[test]
fn break_before_run_is_deferred_then_resolved_on_run() {
    let target = target_hello();
    let out = run_script(&target, &[], &["break add", "run", "quit"]);

    assert_contains(&out, "未実行のため");
    assert_contains(&out, "ブレークポイント 1 を add (0x");
}

/// TC-BP-06 (異常系): 同一アドレスへの重複設置は拒否され、既存の番号が
/// エラーメッセージに含まれる。
#[test]
fn duplicate_breakpoint_at_same_address_is_rejected() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &["run", "break add", "break add", "info breakpoints", "quit"],
    );

    assert_contains(&out, "エラー:");
    assert_contains(&out, "ブレークポイント 1");
    // 拒否されたので2件目は追加されていない。
    assert_not_contains(&out, "ブレークポイント 2");
}

/// TC-BP-07: `info breakpoints` は番号・アドレス・関数名(+オフセット)・
/// ソース位置を表示する。
#[test]
fn info_breakpoints_lists_all_with_location() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &["run", "break add", "break main", "info breakpoints", "quit"],
    );

    assert_contains(&out, "1: 0x");
    assert_contains(&out, "<add+0x");
    assert_contains(&out, "2: 0x");
    assert_contains(&out, "<main+0x");
    assert_contains(&out, "hello.c:");
}

/// TC-BP-08: `delete <n>` は指定番号のブレークポイントを一覧から取り除く。
#[test]
fn delete_removes_breakpoint_from_list() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &[
            "run",
            "break add",
            "info breakpoints",
            "delete 1",
            "info breakpoints",
            "quit",
        ],
    );

    assert_contains(&out, "ブレークポイント 1 を削除しました");
    assert_contains(&out, "ブレークポイントは設定されていません");
}

/// TC-BP-10 (異常系): 存在しない関数名の指定はエラーになる(実行中)。
#[test]
fn break_unknown_function_after_run_errors() {
    let target = target_hello();
    let out = run_script(&target, &[], &["run", "break no_such_function_xyz", "quit"]);

    assert_contains(
        &out,
        "エラー: シンボル 'no_such_function_xyz' が見つかりません",
    );
}

/// TC-BP-09: `fork(2)` 由来の子プロセスにも、`fork` 前に設置した
/// ブレークポイントが自動的に反映される。
#[test]
fn breakpoint_set_before_fork_hits_in_child_process_too() {
    let target = target_fork();
    // work() へ2回 continue する: 親・子のどちらが先でも、2回で両方到達する
    // はず(work は各プロセス1回だけ最初に呼ばれる)。
    let out = run_script(
        &target,
        &[],
        &[
            "break work",
            "run",
            "continue",
            "continue",
            "info threads",
            "quit",
        ],
    );

    assert_count(&out, "ブレークポイントで停止: 0x", 2);
    assert_contains(&out, "[プロセス]");
}

mod break_target_cases {
    use super::*;
    use std::process::Command;

    fn target() -> std::path::PathBuf {
        build_example("break_target", "break_target.c", &["-no-pie"])
    }

    #[track_caller]
    fn assert_stopped_in(output: &str, function: &str) {
        let suffix = format!(" <{function}>");
        assert!(
            output.lines().any(|line| {
                line.starts_with("ブレークポイントで停止:") && line.ends_with(&suffix)
            }),
            "{output}"
        );
    }

    #[test]
    fn deleting_and_reinstalling_breakpoint_changes_stops_in_the_same_run() {
        let out = run_target(&[
            "run",
            "break add",
            "continue",
            "delete 1",
            "break break_target.c:14",
            "continue",
            "continue",
            "break add",
            "delete 2",
            "continue",
        ]);
        let stops: Vec<_> = out
            .lines()
            .filter(|line| line.starts_with("ブレークポイントで停止:"))
            .collect();
        assert_eq!(stops.len(), 4, "{out}");
        for (stop, function) in stops.into_iter().zip(["add", "main", "main", "add"]) {
            assert_stopped_in(stop, function);
        }
        assert_contains(&out, "ブレークポイント 1 を削除しました");
        assert_not_contains(&out, "エラー:");
    }

    #[test]
    fn watchpoint_triggers_between_two_function_breakpoint_stops() {
        let out = run_target(&[
            "run",
            "break add",
            "continue",
            "watch sum",
            "continue",
            "delete 2",
            "continue",
        ]);
        let stops: Vec<_> = out
            .lines()
            .filter(|line| {
                line.starts_with("ブレークポイントで停止:")
                    || line.starts_with("ウォッチポイント 2 がトリガーされました:")
            })
            .collect();
        assert_eq!(stops.len(), 3, "{out}");
        assert_stopped_in(stops[0], "add");
        assert_contains(stops[1], "がトリガーされました: sum");
        assert_contains(&out, "新値 = 0x1");
        assert_stopped_in(stops[2], "add");
        assert_not_contains(&out, "エラー:");
    }

    fn run_target(commands: &[&str]) -> String {
        let target = target();
        let mut commands = commands.to_vec();
        commands.push("quit");
        run_script(&target, &[], &commands)
    }

    fn add_entry_address() -> u64 {
        let target = target();
        let output = Command::new("nm")
            .arg(target)
            .output()
            .expect("failed to run nm");
        assert!(output.status.success(), "nm failed: {:?}", output.stderr);
        let symbols = String::from_utf8(output.stdout).expect("nm output is not UTF-8");
        let entry = symbols
            .lines()
            .find(|line| line.ends_with(" t add"))
            .expect("missing add symbol");
        let address = entry
            .split_whitespace()
            .next()
            .expect("missing add address");
        u64::from_str_radix(address, 16).expect("invalid add address")
    }

    // 正常系

    #[test]
    fn function_breakpoint_stops_in_main() {
        let out = run_target(&["run", "break main", "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_stopped_in(&out, "main");
    }

    #[test]
    fn short_break_alias_stops_in_add() {
        let out = run_target(&["run", "b add", "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_stopped_in(&out, "add");
    }

    #[test]
    fn basename_breakpoint_stops_on_call_line() {
        let out = run_target(&["run", "break break_target.c:14", "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "ブレークポイントで停止:");
        assert_contains(&out, ">  14");
    }

    #[test]
    fn path_suffix_breakpoint_stops_on_print_line() {
        let out = run_target(&["run", "break examples/break_target.c:15", "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "ブレークポイントで停止:");
        assert_contains(&out, ">  15");
    }

    #[test]
    fn absolute_path_breakpoint_stops_on_call_line() {
        let location = format!(
            "break {}:14",
            examples_dir().join("break_target.c").display()
        );
        let out = run_target(&["run", &location, "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "ブレークポイントで停止:");
        assert_contains(&out, ">  14");
    }

    #[test]
    fn address_breakpoint_stops_at_function_entry() {
        let addr = add_entry_address();
        let command = format!("break *{addr:#x}");
        let out = run_target(&["run", &command, "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, &format!("ブレークポイントで停止: {addr:#x} <add>"));
    }

    #[test]
    fn hex_address_without_prefix_stops_at_function_entry() {
        let addr = add_entry_address();
        let command = format!("break *{addr:x}");
        let out = run_target(&["run", &command, "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, &format!("ブレークポイントで停止: {addr:#x} <add>"));
    }

    #[test]
    fn deferred_source_breakpoint_stops_on_requested_line() {
        let out = run_target(&["break break_target.c:15", "run", "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "未実行のため");
        assert_contains(&out, "ブレークポイントで停止:");
        assert_contains(&out, ">  15");
    }

    #[test]
    fn function_breakpoint_stops_on_all_three_calls() {
        let out = run_target(&[
            "run",
            "break add",
            "continue",
            "continue",
            "continue",
            "continue",
        ]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "i=3 total=6");
        assert_count(&out, "ブレークポイントで停止:", 3);
    }

    #[test]
    fn blank_line_breakpoint_moves_to_next_statement() {
        let out = run_target(&["run", "break break_target.c:12", "continue"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "break_target.c:13 (0x");
        assert_contains(&out, ">  13");
    }

    // 異常系
    #[track_caller]
    fn assert_rejected(command: &str, diagnostic: &str) {
        let out = run_target(&["run", command, "info breakpoints"]);
        assert_contains(&out, diagnostic);
        assert_contains(&out, "ブレークポイントは設定されていません");
    }

    #[test]
    fn missing_break_argument_is_rejected() {
        assert_rejected("break", "使い方: break");
    }

    #[test]
    fn missing_hex_digits_is_rejected() {
        assert_rejected("break *", "cannot parse integer from empty string");
    }

    #[test]
    fn non_hexadecimal_address_is_rejected() {
        assert_rejected("break *0xxyz", "invalid digit");
    }

    #[test]
    fn overflowing_hexadecimal_address_is_rejected() {
        assert_rejected("break *0x10000000000000000", "too large");
    }

    #[test]
    fn non_numeric_source_line_is_rejected() {
        assert_rejected(
            "break break_target.c:abc",
            "シンボル 'break_target.c:abc' が見つかりません",
        );
    }

    #[test]
    fn negative_source_line_is_rejected() {
        assert_rejected(
            "break break_target.c:-1",
            "シンボル 'break_target.c:-1' が見つかりません",
        );
    }

    #[test]
    fn overflowing_source_line_is_rejected() {
        assert_rejected(
            "break break_target.c:4294967296",
            "シンボル 'break_target.c:4294967296' が見つかりません",
        );
    }

    #[test]
    fn unknown_source_file_is_rejected() {
        assert_rejected(
            "break no_such_break_target.c:14",
            "ファイル 'no_such_break_target.c' の行番号情報が見つかりません",
        );
    }

    #[test]
    fn data_symbol_used_as_function_is_rejected() {
        assert_rejected(
            "break __data_start",
            "シンボル '__data_start' が見つかりません",
        );
    }

    #[test]
    fn unknown_deferred_function_warns_and_keeps_valid_breakpoint() {
        let out = run_target(&[
            "break missing_break_function",
            "break add",
            "run",
            "continue",
        ]);
        assert_contains(
            &out,
            "警告: ブレークポイント 'missing_break_function' の設置に失敗しました",
        );
        assert_contains(&out, "ブレークポイント 2 を add (0x");
        assert_contains(&out, "ブレークポイントで停止:");
    }

    // 境界値

    #[test]
    fn line_zero_resolves_to_first_statement() {
        let out = run_target(&["run", "break break_target.c:0", "info breakpoints"]);
        assert_contains(&out, "break_target.c:4 (0x");
        assert_not_contains(&out, "エラー:");
    }

    #[test]
    fn first_source_statement_is_accepted() {
        let out = run_target(&["run", "break break_target.c:4", "info breakpoints"]);
        assert_contains(&out, "break_target.c:4 (0x");
        assert_not_contains(&out, "エラー:");
    }

    #[test]
    fn last_source_statement_is_accepted() {
        let out = run_target(&["run", "break break_target.c:19", "info breakpoints"]);
        assert_contains(&out, "break_target.c:19 (0x");
        assert_not_contains(&out, "エラー:");
    }

    #[test]
    fn line_after_last_statement_is_rejected() {
        assert_rejected(
            "break break_target.c:20",
            "20 行目以降に実行可能なコードが見つかりません",
        );
    }

    #[test]
    fn maximum_source_line_number_is_parsed() {
        assert_rejected(
            "break break_target.c:4294967295",
            "4294967295 行目以降に実行可能なコードが見つかりません",
        );
    }
}

#[test]
fn breakpoint_added_after_fork_patches_and_restores_both_processes() {
    let mut session = Session::spawn(&target_fork(), &[]);
    // Lock the parent before fork so the child stays in its initial ptrace stop.
    session.send(&["break work", "run", "lock 1", "continue", "syms finish_msg"]);
    let output = session.sync();
    let address = output
        .lines()
        .find(|line| line.ends_with(" finish_msg") && line.starts_with("0x"))
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or_else(|| panic!("missing finish_msg address\n{output}"));
    let dump = format!("thread apply all x/8 {address}");
    let install = format!("break *{address}");

    session.send(&[&dump, &install, &dump, "delete 2", &dump, "quit"]);
    let output = session.finish();
    let dump_prefix = format!("{address}:");
    let dumps: Vec<Vec<_>> = output
        .lines()
        .filter_map(|line| line.strip_prefix(&dump_prefix))
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(dumps.len(), 6, "{output}");
    let original = &dumps[0];
    assert_eq!(original.len(), 8, "{output}");
    assert_ne!(original[0], "cc", "{output}");
    let mut patched = original.clone();
    patched[0] = "cc";

    for (dump, expected) in dumps
        .iter()
        .zip([original, original, &patched, &patched, original, original])
    {
        assert_eq!(dump, expected, "{output}");
    }
    assert_contains(&output, "ブレークポイント 2 を削除しました");
    assert_not_contains(&output, "エラー:");
}

#[test]
fn conditional_breakpoint_skips_false_hits_and_stops_in_matching_call() {
    let target = build_example("conditional_break_target", "break_target.c", &["-no-pie"]);
    for prefix in [
        vec!["run", "break add if right == 2 && left == 1"],
        vec!["break add if right == 2 && left == 1", "run"],
    ] {
        let mut commands = prefix;
        commands.extend([
            "info breakpoints",
            "continue",
            "print right",
            "print left",
            "continue",
            "quit",
        ]);
        let out = run_script(&target, &[], &commands);
        assert_contains(&out, "if right == 2 && left == 1");
        assert_contains(&out, "right = 2");
        assert_contains(&out, "left = 1");
        assert_eq!(out.matches("ブレークポイントで停止:").count(), 1, "{out}");
        assert_contains(&out, "code=0");
    }
}

#[test]
fn conditional_source_breakpoint_works_with_pie_and_short_circuiting() {
    let target = build_example(
        "conditional_break_pie",
        "break_target.c",
        &["-fPIE", "-pie"],
    );
    let out = run_script(
        &target,
        &[],
        &[
            "break break_target.c:14 if i == 3 || (0 && missing_variable)",
            "run",
            "continue",
            "print i",
            "continue",
            "quit",
        ],
    );
    assert_contains(&out, "i = 3");
    assert_eq!(out.matches("ブレークポイントで停止:").count(), 1, "{out}");
    assert_contains(&out, "code=0");
}

#[test]
fn invalid_conditions_are_rejected_without_installing_a_breakpoint() {
    let target = target_hello();
    let out = run_script(
        &target,
        &[],
        &[
            "break add if",
            "break add if 1 ==",
            "break add unexpected",
            "info breakpoints",
            "quit",
        ],
    );
    assert_contains(&out, "使い方: break");
    assert_contains(&out, "エラー:");
    assert_not_contains(&out, "未実行のため");
    assert_not_contains(&out, "1: 0x");
}

#[test]
fn condition_evaluation_error_leaves_target_stopped_and_debugger_usable() {
    let target = build_example("conditional_break_target", "break_target.c", &["-no-pie"]);
    for condition in ["missing_variable", "1 / 0", "*0"] {
        let command = format!("break add if {condition}");
        let out = run_script(
            &target,
            &[],
            &[
                &command,
                "run",
                "continue",
                "print right",
                "delete 1",
                "continue",
                "quit",
            ],
        );
        assert_contains(&out, "ブレークポイント条件の評価に失敗しました");
        assert_contains(&out, "right = 1");
        assert_contains(&out, "code=0");
    }
}

#[test]
fn duplicate_conditional_breakpoint_preserves_original_condition() {
    let target = build_example("conditional_break_target", "break_target.c", &["-no-pie"]);
    let out = run_script(
        &target,
        &[],
        &[
            "run",
            "break add if right == 2",
            "break add if right == 3",
            "continue",
            "print right",
            "continue",
            "quit",
        ],
    );
    assert_contains(&out, "エラー:");
    assert_contains(&out, "right = 2");
    assert_eq!(out.matches("ブレークポイントで停止:").count(), 1, "{out}");
}

#[test]
fn conditional_address_breakpoint_uses_registers_before_function_prologue() {
    let target = build_example("conditional_break_target", "break_target.c", &["-no-pie"]);
    let nm = std::process::Command::new("nm")
        .arg(&target)
        .output()
        .unwrap();
    assert!(nm.status.success());
    let symbols = String::from_utf8(nm.stdout).unwrap();
    let address = symbols
        .lines()
        .find(|line| line.ends_with(" t add"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let command = format!("b *0x{address} if $rsi == 2");
    let out = run_script(
        &target,
        &[],
        &[
            "run",
            &command,
            "continue",
            "print/d $rsi",
            "continue",
            "quit",
        ],
    );
    assert_contains(&out, "$rsi = 2");
    assert_eq!(out.matches("ブレークポイントで停止:").count(), 1, "{out}");
    assert_contains(&out, "code=0");
}

/// TC-BP-11 (異常系): 存在しない番号の `delete` はエラーになり、番号の無い
/// `delete` は使い方を表示する。他のブレークポイントには影響しない。
#[test]
fn deleting_unknown_breakpoint_reports_error_and_keeps_the_others() {
    let target = build_example("break_target", "break_target.c", &[]);
    let out = run_script(
        &target,
        &[],
        &[
            "delete 1",
            "break add",
            "break break_target.c:15",
            "run",
            "delete 9",
            "delete",
            "delete abc",
            "delete 2",
            "delete 2",
            "info breakpoints",
            "continue",
            "delete 1",
            "continue",
            "delete 1",
            "quit",
        ],
    );

    // 起動前、削除済み、プロセス終了後のどれでも同じエラーになる。
    assert_count(&out, "エラー: ブレークポイント 1 は存在しません", 2);
    assert_count(&out, "エラー: ブレークポイント 9 は存在しません", 1);
    assert_count(&out, "エラー: ブレークポイント 2 は存在しません", 1);
    assert_count(&out, "エラー:", 4);
    assert_count(&out, "使い方: delete <番号>", 2);
    assert_count(&out, "ブレークポイント 1 を削除しました", 1);
    assert_count(&out, "ブレークポイントで停止:", 1);
    assert_contains(&out, "\n1: 0x");
    assert_not_contains(&out, "\n2: 0x");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-BP-12: アドレス指定の `break` は起動前と終了後にはエラーになり、
/// 一覧に残らない。番号も消費せず、起動後は同じ指定で停止できる。
#[test]
fn address_breakpoint_is_rejected_unless_the_process_is_running() {
    let target = build_example("break_target_no_pie", "break_target.c", &["-no-pie"]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&["syms add"]);
    let symbols = session.sync();
    let address = symbols
        .lines()
        .find(|line| line.ends_with(" add"))
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or_else(|| panic!("add is missing\n{symbols}"));
    let install = format!("break *{address}");
    let conditional = format!("break *{address} if 1");
    let error = "エラー: アドレス指定のブレークポイントは、プロセスの実行中にだけ設定できます";

    session.send(&[&install, &conditional, "info breakpoints"]);
    let before = session.sync();
    assert_count(&before, error, 2);
    assert_contains(&before, "ブレークポイントは設定されていません");

    session.send(&["run", &install, "continue"]);
    let running = session.sync()[before.len()..].to_string();
    assert_contains(&running, "ブレークポイント 1 を ");
    assert_contains(&running, "ブレークポイントで停止:");
    assert_not_contains(&running, "エラー:");

    session.send(&["delete 1", "continue", &install, "info breakpoints", "quit"]);
    let out = session.finish();
    assert_contains(&out, "プロセスは終了しました");
    assert_count(&out, error, 3);
    assert_count(&out, "ブレークポイントは設定されていません", 2);
}

/// TC-BP-13: 終了後や `kill` 後に `run` し直しても、ブレークポイントは番号・
/// アドレス・条件を保って引き継がれる。削除したものは復活しない。
#[test]
fn breakpoints_survive_rerun_with_their_ids_and_conditions() {
    for (name, flags) in [
        ("break_target_pie", &["-fPIE", "-pie"][..]),
        ("break_target_no_pie", &["-no-pie"][..]),
    ] {
        let target = build_example(name, "break_target.c", flags);
        let mut session = Session::spawn(&target, &[]);
        session.send(&["run", "syms add"]);
        let symbols = session.sync();
        let entry = symbols
            .lines()
            .find(|line| line.ends_with(" add"))
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or_else(|| panic!("add is missing\n{symbols}"));
        session.send(&[
            "break main",
            "break add",
            "break break_target.c:15 if i == 2",
            &format!("break *{entry}"),
            "delete 1",
        ]);

        // 1つの実行の一覧と、終了するまでに停止した回数を確かめる。
        let mut listings = Vec::new();
        for restart in [&["continue"; 8][..], &["kill"], &["continue"; 8]] {
            let start = session.sync().len();
            session.send(&["info breakpoints"]);
            let listing = session.sync()[start..].to_string();
            let mut lines: Vec<_> = listing
                .lines()
                .filter(|line| line.contains(" <") || line.contains(" if "))
                .map(str::to_string)
                .collect();
            lines.sort();
            listings.push(lines);

            let start = session.sync().len();
            session.send(restart);
            let ran = session.sync()[start..].to_string();
            if restart.len() > 1 {
                // add の先頭と本体で3回ずつ、15行目は i == 2 の1回だけ。
                assert_count(&ran, "ブレークポイントで停止:", 7);
                assert_contains(&ran, "プロセスは終了しました (code=0)");
            }
            session.send(&["run"]);
        }
        let expected = &listings[0];
        assert_eq!(expected.len(), 4, "{expected:?}");
        assert!(expected.contains(&"    if i == 2".to_string()));
        for listing in &listings {
            assert_eq!(listing, expected);
        }

        // 終了後に削除したものは、次の実行では停止しない。
        session.send(&["kill", "delete 2", "delete 4", "run"]);
        let start = session.sync().len();
        session.send(&["continue", "continue", "quit"]);
        let out = session.finish();
        assert_count(&out[start..], "ブレークポイントで停止:", 1);
        assert_contains(&out[start..], "プロセスは終了しました (code=0)");
        assert_not_contains(&out, "エラー:");
        assert_not_contains(&out, "警告:");
    }
}

/// TC-BP-14: 起動直後にはまだ読み込まれていない共有ライブラリ内の
/// ブレークポイントは、警告を表示して取り除き、残りは引き継ぐ。
#[test]
fn rerun_drops_unmapped_library_breakpoint_with_a_warning() {
    let target = build_example("break_target_pie", "break_target.c", &["-fPIE", "-pie"]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break main", "run", "continue", "print *($rbp+8)"]);
    let out = session.sync();
    // main の戻り先は libc の中にある。
    let library = out
        .lines()
        .find_map(|line| line.strip_prefix("*($rbp+8) = "))
        .and_then(|value| value.split_whitespace().next())
        .unwrap_or_else(|| panic!("return address is missing\n{out}"));
    session.send(&[&format!("break *{library}"), "delete 1", "break add"]);
    session.send(&["continue"; 5]);
    let first = session.sync();
    assert_count(&first[out.len()..], "ブレークポイントで停止:", 4);
    assert_contains(&first, "プロセスは終了しました (code=0)");

    session.send(&["run", "info breakpoints"]);
    session.send(&["continue"; 4]);
    session.send(&["quit"]);
    let all = session.finish();
    assert_count(&all, "警告: ブレークポイント 2 (", 1);
    let rerun = &all[first.len()..];
    assert_not_contains(rerun, "\n2: ");
    assert_contains(rerun, "3: 0x");
    assert_count(rerun, "ブレークポイントで停止:", 3);
    assert_contains(rerun, "プロセスは終了しました (code=0)");
    assert_not_contains(&all, "エラー:");
}

/// `info breakpoints` を実行し、一覧の行だけを表示された順に返す。
fn breakpoint_listing(session: &mut Session) -> Vec<String> {
    let start = session.sync().len();
    session.send(&["info breakpoints"]);
    session.sync()[start..]
        .lines()
        .filter(|line| line.contains(": ") || line.starts_with("    if "))
        .map(|line| line.trim_end().to_string())
        .collect()
}

/// TC-BP-15: 起動前に指定したブレークポイントも番号順に一覧表示され、
/// 削除できる。残りは同じ番号で設置される。
#[test]
fn deferred_breakpoints_are_listed_and_can_be_deleted() {
    let target = build_example("break_target_no_pie", "break_target.c", &["-no-pie"]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break main", "break break_target.c:15 if i == 2"]);
    session.send(&["break add"]);
    assert_eq!(
        breakpoint_listing(&mut session),
        [
            "1: main (未実行)",
            "2: break_target.c:15 (未実行)",
            "    if i == 2",
            "3: add (未実行)",
        ]
    );
    session.send(&["delete 1", "delete 1"]);
    assert_eq!(breakpoint_listing(&mut session).len(), 3);

    session.send(&["run"]);
    let listing = breakpoint_listing(&mut session);
    assert_eq!(listing.len(), 3, "{listing:?}");
    assert!(listing[0].starts_with("2: 0x"), "{listing:?}");
    assert_eq!(listing[1], "    if i == 2");
    assert!(listing[2].starts_with("3: 0x"), "{listing:?}");

    session.send(&["continue"; 5]);
    session.send(&["quit"]);
    let out = session.finish();
    assert_contains(&out, "ブレークポイント 1 を削除しました");
    assert_count(&out, "エラー:", 1);
    assert_contains(&out, "エラー: ブレークポイント 1 は存在しません");
    // add で3回、15行目は i == 2 の1回だけ。main では停止しない。
    assert_count(&out, "ブレークポイントで停止:", 4);
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-BP-16: 「(未実行)」は、`kill` 後と終了後にも表示され、`run` し直すと消える。
#[test]
fn breakpoints_are_listed_as_inactive_after_the_process_ends() {
    let target = build_example("break_target_no_pie", "break_target.c", &["-no-pie"]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break add", "run"]);
    let running = breakpoint_listing(&mut session);
    assert_eq!(running.len(), 1, "{running:?}");
    assert!(running[0].starts_with("1: 0x"), "{running:?}");
    assert_not_contains(&running[0], "(未実行)");
    let inactive = [format!("{} (未実行)", running[0])];

    session.send(&["kill"]);
    assert_eq!(breakpoint_listing(&mut session), inactive);
    session.send(&["run"]);
    assert_eq!(breakpoint_listing(&mut session), running);
    session.send(&["continue"; 4]);
    assert_eq!(breakpoint_listing(&mut session), inactive);

    session.send(&["break main"]);
    let mixed = breakpoint_listing(&mut session);
    assert_eq!(mixed, [inactive[0].as_str(), "2: main (未実行)"]);
    session.send(&["run"]);
    let restarted = breakpoint_listing(&mut session);
    assert_eq!(restarted.len(), 2, "{restarted:?}");
    assert_eq!(restarted[0], running[0]);
    assert!(restarted[1].starts_with("2: 0x"), "{restarted:?}");
    assert_not_contains(&restarted[1], "(未実行)");
    session.send(&["quit"]);
    assert_not_contains(&session.finish(), "エラー:");
}

/// `fork_running_target.c` を `mode` で起動し、`function` で停止する。もう
/// 片方のプロセスは動き続けている。
fn stop_beside_running_process(mode: &str, function: &str) -> Session {
    let target = build_example(
        "fork_running_target",
        "fork_running_target.c",
        &["-pthread"],
    );
    let mut session = Session::spawn(&target, &[mode]);
    session.send(&[&format!("break {function}"), "run", "continue"]);
    assert_contains(&session.sync(), &format!("<{function}>"));
    session
}

/// 最後まで実行し、`code` で終了したことを確かめて、全出力を返す。
fn finish_with_code(mut session: Session, code: i32) -> String {
    // 子の終了を知らせる SIGCHLD でも停止する。
    session.send(&["continue", "continue"]);
    session.wait_for(
        &format!("プロセスは終了しました (code={code})"),
        Duration::from_secs(10),
    );
    session.send(&["quit"]);
    let out = session.finish();
    assert_not_contains(&out, "SIGSTOP");
    assert_not_contains(&out, "停止 (SIGTRAP)");
    out
}

/// TC-BP-17: `fork` の子が動いている間に設定したブレークポイントでも、
/// 子が停止する。子のメインスレッドが先に終了していてもよい。
#[test]
fn breakpoint_applies_to_a_running_child_process() {
    for mode in ["parent", "thread"] {
        let mut session = stop_beside_running_process(mode, "parent_ready");
        session.send(&["break work", "continue"]);
        let out = session.sync();
        assert_count(&out, "<work>", 1);
        // 子で停止し、子のメモリが変更されている。
        assert_contains(&finish_with_code(session, 4), "(code=4)");
    }
}

/// TC-BP-18: 子で停止している間に設定すると、動いている親にも反映される。
#[test]
fn breakpoint_set_in_a_child_applies_to_the_running_parent() {
    let mut session = stop_beside_running_process("child", "child_ready");
    session.send(&["break work", "continue"]);
    let mut out = session.sync();
    // 先に子の終了を知らせる SIGCHLD で停止することがある。
    if !out.contains("<work>") {
        session.send(&["continue"]);
        out = session.sync();
    }
    assert_count(&out, "<work>", 1);
    finish_with_code(session, 3);
}

/// TC-BP-19: 動いている子からもブレークポイントが取り除かれ、メモリが
/// 元に戻る。設定と削除を繰り返しても、余計な停止は起きない。
#[test]
fn deleting_a_breakpoint_restores_a_running_child_process() {
    let mut session = stop_beside_running_process("parent", "parent_ready");
    for id in 2..12 {
        session.send(&["break work", &format!("delete {id}")]);
    }
    let out = finish_with_code(session, 3);
    assert_not_contains(&out, "<work>");
    assert_not_contains(&out, "エラー:");
}
