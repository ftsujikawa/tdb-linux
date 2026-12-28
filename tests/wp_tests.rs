//! ウォッチポイント (REQ-WP-*) の結合テスト。テスト仕様書 3章 (TC-WP-*) 対応。

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;
use support::*;

/// TC-WP-01 / TC-WP-05: `watch <変数名>` で書き込み監視を設定でき、
/// 実際の書き込みで発火して旧値/新値が表示される。
/// `watch` は裸の変数名のみ対応(`ts->a` 等のチェーン式は不可)。
#[test]
fn watch_local_variable_triggers_on_write() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &[
            "break add",
            "run",
            "continue",
            "watch c",
            "continue",
            "quit",
        ],
    );

    assert_contains(&out, "ウォッチポイント 2 を c (0x");
    assert_contains(&out, "新値 = 0x1e"); // c = a + b = 10 + 20 = 30 = 0x1e
}

/// TC-WP-03 (異常系): アライメント違反のアドレス指定はエラーになる。
#[test]
fn watch_unaligned_address_is_rejected() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &["break add", "run", "continue", "watch *($rsp+1) 4", "quit"],
    );

    assert_contains(&out, "エラー:");
}

/// TC-WP-04 (異常系): ウォッチポイントは最大4つまで。5つ目はエラー。
#[test]
fn watch_rejects_fifth_watchpoint() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &[
            "break add",
            "run",
            "continue",
            "watch *$rsp 1",
            "watch *($rsp+8) 1",
            "watch *($rsp+16) 1",
            "watch *($rsp+24) 1",
            "watch *($rsp+32) 1",
            "info watchpoints",
            "quit",
        ],
    );

    assert_count(
        &out,
        "ウォッチポイント",
        4 /* 設定成功メッセージ */ + 1, /* info watchpoints ヘッダは別文言 */
    );
    assert_contains(&out, "エラー:");
}

/// TC-WP-06: `info watchpoints` は番号・ラベル・アドレス・幅・現在値を表示する。
#[test]
fn info_watchpoints_lists_configured_entries() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &[
            "break add",
            "run",
            "continue",
            "watch c",
            "info watchpoints",
            "quit",
        ],
    );

    assert_contains(&out, "2: c (0x");
    assert_contains(&out, "バイト)");
    assert_contains(&out, "現在値 = 0x");
}

/// TC-WP-07: `watch` はマルチスレッド対象で複数スレッドをまたいで発火する。
#[test]
fn watch_triggers_across_multiple_threads() {
    let target = target_thread();
    let out = run_script(
        &target,
        &[],
        &[
            "break worker",
            "run",
            "continue",
            "watch counter",
            "continue",
            "continue",
            "continue",
            "quit",
        ],
    );

    assert_contains(&out, "ウォッチポイント 2 を counter");
    assert_contains(&out, "旧値");
    assert_contains(&out, "新値");
}

#[test]
fn address_watchpoints_default_to_eight_bytes_and_validate_explicit_lengths() {
    let out = run_script(
        &target_hello(),
        &[],
        &[
            "lang en",
            "run",
            "watch *$rsp nope",
            "watch *$rsp 3",
            "watch *$rsp",
            "info watchpoints",
            "delete 1",
            "info watchpoints",
            "quit",
        ],
    );
    assert_count(&out, "Error:", 2);
    assert_contains(&out, "Watchpoint 1 set at");
    assert_contains(&out, "8 bytes)  current value =");
    assert_contains(&out, "Watchpoint 1 deleted");
    assert_contains(&out, "No watchpoints are set");
}

/// `watch_target.c` の `marker` がある行に設定する `break` コマンド。
fn watch_target_breakpoint(marker: &str) -> String {
    let line = include_str!("../examples/watch_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1;
    format!("break watch_target.c:{line}")
}

/// `watch_target.c` の変数が初期化され、これから書き込まれる位置で停止する。
fn stop_before_watched_writes() -> Session {
    let target = build_example("watch_target", "watch_target.c", &[]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&[
        &watch_target_breakpoint("/* start watching */"),
        "run",
        "continue",
    ]);
    assert_contains(&session.sync(), "ブレークポイントで停止:");
    session
}

/// TC-WP-08: 1/2/4/8バイトの変数を同時に監視でき、それぞれの書き込みで
/// 停止して、その幅の旧値と新値を表示する。
#[test]
fn watch_supports_every_width_with_the_value_of_that_width() {
    let mut session = stop_before_watched_writes();
    session.send(&["watch byte", "watch half", "watch word", "watch quad"]);
    let start = session.sync().len();
    session.send(&["continue"; 4]);
    let out = session.sync()[start..].to_string();

    let mut rest = out.as_str();
    for (label, old, new) in [
        ("2 がトリガーされました: byte", "0x4", "0x28"),
        // -50 は、隣の変数を含まない2バイトの値として表示される。
        ("3 がトリガーされました: half", "0x5", "0xffce"),
        ("4 がトリガーされました: word", "0x6", "0x3c"),
        ("5 がトリガーされました: quad", "0x7", "0x46"),
    ] {
        // 書き込まれた順に、1回ずつ停止する。
        let (_, after) = rest
            .split_once(label)
            .unwrap_or_else(|| panic!("missing {label}\n{out}"));
        let values: Vec<_> = after.lines().skip(1).take(2).map(str::trim).collect();
        assert_eq!(
            values,
            [format!("旧値 = {old}"), format!("新値 = {new}")],
            "{out}"
        );
        rest = after;
    }
    assert_count(&out, "がトリガーされました", 4);
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-09: 削除したウォッチポイントでは停止せず、空いた枠を再利用できる。
/// 削除済みの番号をもう一度 `delete` するとエラーになる。
#[test]
fn deleted_watchpoint_no_longer_stops_and_frees_its_slot() {
    let mut session = stop_before_watched_writes();
    session.send(&["watch byte", "watch half", "watch word", "watch quad"]);
    session.send(&["delete 2", "delete 2", "delete 3", "watch word"]);
    session.send(&["info watchpoints"]);
    let start = session.sync().len();
    session.send(&["continue"]);
    let stopped = session.sync()[start..].to_string();
    session.send(&["quit"]);
    let out = session.finish();

    assert_contains(&out, "ウォッチポイント 2 を削除しました");
    assert_count(&out, "エラー:", 1);
    assert_contains(&out, "2 は存在しません");
    assert_contains(&out, "\n6: word (");
    assert_not_contains(&out, "\n2: byte (");
    // byte と half への書き込みでは止まらず、word で初めて停止する。
    assert_contains(&stopped, "がトリガーされました: word");
    assert_not_contains(&stopped, "byte (");
    assert_not_contains(&stopped, "half (");
}

/// TC-WP-10: 監視範囲は指定した幅ちょうどになる。隣の変数への書き込みでは
/// 停止せず、最後の1バイトだけの書き込みでは停止する。
#[test]
fn watch_covers_exactly_the_requested_width() {
    let mut session = stop_before_watched_writes();
    session.send(&[
        "watch *&shorts+2 2", // shorts[1]
        &watch_target_breakpoint("/* start last bytes */"),
        "info watchpoints",
    ]);
    let setup = session.sync();
    assert_contains(&setup, "2バイト)  現在値 = 0x2\n");
    let start = setup.len();
    session.send(&["continue"]);
    let neighbours = session.sync()[start..].to_string();
    // 両隣の shorts[0] と shorts[2] への書き込みを通り過ぎる。
    assert_contains(&neighbours, "ブレークポイントで停止:");
    assert_not_contains(&neighbours, "がトリガーされました");

    session.send(&["watch half", "watch word", "watch quad"]);
    let start = session.sync().len();
    session.send(&["continue"; 4]);
    let out = session.sync()[start..].to_string();
    session.send(&["quit"]);
    session.finish();

    assert_count(&out, "がトリガーされました", 4);
    for value in ["0x102", "0x1ce", "0x100003c", "0x100000000000046"] {
        assert_contains(&out, &format!("新値 = {value}\n"));
    }
}

const SCOPE_ENDED: &str = "を削除しました: 変数の有効範囲(関数)を抜けました";

/// `scope_target.c` の `marker` がある行番号。
fn scope_line(marker: &str) -> usize {
    include_str!("../examples/scope_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1
}

/// `scope_target.c` を `mode` で起動し、`marker` の行(条件付きも可)で停止する。
fn stop_in_scope_target(mode: &str, marker: &str, condition: &str) -> Session {
    let target = build_example("scope_target", "scope_target.c", &["-pthread"]);
    let mut session = Session::spawn(&target, &[mode]);
    let line = scope_line(marker);
    session.send(&[
        &format!("break scope_target.c:{line}{condition}"),
        "run",
        "continue",
    ]);
    assert_contains(&session.sync(), "ブレークポイントで停止:");
    session
}

/// コマンドを実行し、その間の出力だけを返す。
fn output_of(session: &mut Session, commands: &[&str]) -> String {
    let start = session.sync().len();
    session.send(commands);
    session.sync()[start..].to_string()
}

/// TC-WP-11: ローカル変数の監視は、関数から戻った時点で削除を報告して
/// 停止する。同じ場所を使う次の呼び出しでは停止せず、枠も空く。
#[test]
fn local_watchpoint_is_deleted_when_its_function_returns() {
    let mut session = stop_in_scope_target("total", "/* total body */", "");
    let out = output_of(
        &mut session,
        &["delete 1", "watch sum", "continue", "continue"],
    );
    assert_count(&out, "がトリガーされました: sum", 2);

    let out = output_of(&mut session, &["continue", "print $rip", "i w"]);
    assert_contains(&out, &format!("ウォッチポイント 2 (sum) {SCOPE_ENDED}"));
    assert_not_contains(&out, "がトリガーされました");
    // 呼び出し元の、戻った直後の位置が表示される。
    let call = scope_line("sink = total(1);");
    assert_contains(&out, &format!("> {call:>3}\t"));
    assert_contains(&out, "ウォッチポイントは設定されていません");

    let out = output_of(&mut session, &["continue"]);
    assert_not_contains(&out, "ウォッチポイント");
    assert_not_contains(&out, "停止");
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-12: どの実行コマンドで関数から戻っても、同じように削除される。
#[test]
fn every_execution_command_reports_the_end_of_the_watch_scope() {
    for command in ["step", "next", "stepi", "nexti", "up", "continue"] {
        let mut session = stop_in_scope_target("total", "/* total end */", "");
        // 戻った後の2回目の `total` に入る前に確かめるため、1回ずつ進める。
        let mut out = output_of(&mut session, &["delete 1", "watch sum"]);
        for _ in 0..6 {
            out += &output_of(&mut session, &[command]);
            if out.contains(SCOPE_ENDED) {
                break;
            }
        }
        assert_count(&out, SCOPE_ENDED, 1);
        assert_not_contains(&out, "エラー:");
        // `rip` がずれていれば、以後の実行は正常に終わらない。
        let out = output_of(&mut session, &["info watchpoints", "continue"]);
        assert_contains(&out, "ウォッチポイントは設定されていません");
        assert_contains(&out, "プロセスは終了しました (code=0)");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-WP-13: スタックで渡された仮引数も対象になる。一方、`static` 変数と
/// アドレスで指定した監視は、関数から戻っても残る。
#[test]
fn only_variables_of_the_frame_are_tied_to_the_function() {
    let mut session = stop_in_scope_target("seventh", "/* seventh body */", "");
    let out = output_of(&mut session, &["watch g", "continue", "continue"]);
    assert_count(&out, "がトリガーされました: g", 1);
    assert_contains(&out, &format!("ウォッチポイント 2 (g) {SCOPE_ENDED}"));
    session.send(&["quit"]);
    session.finish();

    let mut session = stop_in_scope_target("total", "/* total body */", "");
    let out = output_of(
        &mut session,
        &["delete 1", "watch calls", "watch *&sum 4", "i w"],
    );
    assert_contains(&out, "\n2: calls (");
    // 1回の呼び出しごとに、sum は2回、calls は1回書き込まれる。
    let out = output_of(&mut session, &["continue"; 6]);
    assert_count(&out, "がトリガーされました: calls", 2);
    assert_count(&out, "がトリガーされました: *0x", 4);
    assert_not_contains(&out, SCOPE_ENDED);
    let out = output_of(&mut session, &["delete 2", "delete 3", "continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-14: 再帰の内側から同じアドレスへ戻っても、監視している呼び出しが
/// 続いている間は削除も停止もしない。
#[test]
fn recursive_calls_do_not_end_the_watch_scope_early() {
    let mut session = stop_in_scope_target("factorial", "/* factorial body */", " if n == 2");
    let out = output_of(&mut session, &["delete 1", "watch result"]);
    assert_contains(&out, "に設定しました");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "新値 = 0x1\n");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "新値 = 0x2\n");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, SCOPE_ENDED);
    let out = output_of(&mut session, &["continue"]);
    assert_not_contains(&out, "停止");
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();

    // `next` でまたいだ呼び出しの奥で、同じアドレスを通る場合。
    let mut session = stop_in_scope_target("nested", "/* nested call */", "");
    let out = output_of(&mut session, &["watch local", "next"]);
    let after = scope_line("/* after nested call */");
    assert_contains(&out, &format!("> {after:>3}\t"));
    assert_not_contains(&out, SCOPE_ENDED);
    let out = output_of(&mut session, &["print depth", "continue", "continue"]);
    assert_contains(&out, "depth = 1");
    assert_count(&out, "がトリガーされました: local", 1);
    assert_count(&out, SCOPE_ENDED, 1);
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-15: 戻り先にユーザーのブレークポイントがあれば両方を報告する。
/// どちらかを削除しても、もう片方は働き続ける。
#[test]
fn watch_scope_end_coexists_with_a_user_breakpoint() {
    let mut return_address = String::new();
    for (delete, scope_ends, breakpoint_hits) in
        [("", 1, 1), ("delete 3", 1, 0), ("delete 2", 0, 1)]
    {
        let mut session = stop_in_scope_target("total", "/* total end */", "");
        let out = output_of(&mut session, &["watch sum", "print *($rbp+8)"]);
        let value = out
            .lines()
            .find_map(|line| line.strip_prefix("*($rbp+8) = "))
            .and_then(|value| value.split_whitespace().next())
            .unwrap_or_else(|| panic!("return address is missing\n{out}"));
        return_address.replace_range(.., value);
        let out = output_of(
            &mut session,
            &[&format!("break *{return_address}"), "info breakpoints"],
        );
        assert_contains(&out, "ブレークポイント 3 を ");
        assert_not_contains(&out, "エラー:");
        // 内部用のブレークポイントは一覧に現れない。
        assert_count(&out, " <", 2);

        let out = output_of(&mut session, &[delete, "delete 1", "continue"]);
        assert_count(&out, SCOPE_ENDED, scope_ends);
        assert_count(&out, "ブレークポイントで停止:", breakpoint_hits);
        let out = output_of(&mut session, &["continue"]);
        assert_not_contains(&out, "停止");
        assert_contains(&out, "プロセスは終了しました (code=0)");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-WP-16: 別のスレッドが同じアドレスを通っても、停止も削除もしない。
#[test]
fn other_threads_do_not_end_the_watch_scope() {
    let mut session = stop_in_scope_target("threads", "/* first thread */", "");
    let out = output_of(&mut session, &["delete 1", "watch seen", "continue"]);
    assert_contains(&out, "がトリガーされました: seen");
    // もう片方のスレッドが5回通り過ぎた後に、監視中のスレッドが戻る。
    let out = output_of(&mut session, &["continue", "print id"]);
    assert_count(&out, SCOPE_ENDED, 1);
    assert_not_contains(&out, "停止");
    assert_contains(&out, "id = 1\n");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-17: 監視中に `fork` した子が、削除後に同じアドレスへ戻っても
/// 正常に実行を続ける。
#[test]
fn forked_child_returns_past_the_deleted_scope_breakpoint() {
    let mut session = stop_in_scope_target("fork", "/* spawn body */", "");
    let out = output_of(
        &mut session,
        &["delete 1", "watch before", "continue", "continue"],
    );
    assert_count(&out, SCOPE_ENDED, 1);
    // 子の終了を知らせる SIGCHLD でも一度停止する。
    session.send(&["continue", "continue"]);
    let out = session.wait_for("プロセスは終了しました (code=0)", Duration::from_secs(10));
    assert_contains(&out, "code=3");
    // 子に残ったウォッチポイントの設定でも停止しない。
    assert_not_contains(&out, "停止 (SIGTRAP)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-18: リーク追跡と併用しても、両方が働く。
#[test]
fn watch_scope_end_works_with_leak_tracking() {
    let mut session = stop_in_scope_target("leak", "/* allocate body */", "");
    let out = output_of(
        &mut session,
        &["leak on", "delete 1", "watch size", "continue", "continue"],
    );
    assert_count(&out, "がトリガーされました: size", 2);
    let out = output_of(&mut session, &["continue"]);
    assert_count(&out, SCOPE_ENDED, 1);
    let out = output_of(&mut session, &["continue", "leaks"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_contains(&out, "24 バイト  確保元: malloc (");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-19: `longjmp` で戻り先を通らずに抜けた場合は、同じ場所が
/// 上書きされた時点で、トリガーではなく有効範囲の終わりとして報告する。
#[test]
fn watch_scope_left_by_longjmp_is_detected_at_the_next_write() {
    let mut session = stop_in_scope_target("longjmp", "/* jump body */", "");
    let out = output_of(&mut session, &["delete 1", "watch skipped", "continue"]);
    assert_contains(&out, "がトリガーされました: skipped");
    let out = output_of(&mut session, &["continue", "info watchpoints"]);
    assert_count(&out, SCOPE_ENDED, 1);
    assert_not_contains(&out, "がトリガーされました");
    assert_contains(&out, "ウォッチポイントは設定されていません");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-20: `watch` の後に作られたスレッドと `fork` の子にも監視が
/// 反映され、それぞれの書き込みで必ず停止する。
#[test]
fn watchpoint_applies_to_threads_and_processes_created_later() {
    let target = build_example(
        "watch_thread_target",
        "watch_thread_target.c",
        &["-pthread"],
    );
    let line = include_str!("../examples/watch_thread_target.c")
        .lines()
        .position(|line| line.contains("/* before threads */"))
        .expect("marker line should exist")
        + 1;
    let mut session = Session::spawn(&target, &[]);
    session.send(&[
        &format!("break watch_thread_target.c:{line}"),
        "run",
        "continue",
        "watch shared",
    ]);
    for (old, new) in [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)] {
        let out = output_of(&mut session, &["continue"]);
        assert_count(&out, "がトリガーされました: shared", 1);
        assert_contains(&out, &format!("旧値 = {old:#x}\n  新値 = {new:#x}\n"));
    }
    // 子の終了を知らせる SIGCHLD でも一度停止する。
    session.send(&["continue", "continue"]);
    session.wait_for("プロセスは終了しました (code=0)", Duration::from_secs(10));
    session.send(&["quit"]);
    session.finish();
}

/// `watch_running_target.c` を起動し、`marker` の行で停止する。
fn stop_in_running_target(args: &[&str], marker: &str) -> Session {
    let target = build_example(
        "watch_running_target",
        "watch_running_target.c",
        &["-pthread"],
    );
    let mut session = Session::spawn(&target, args);
    session.send(&[&running_target_breakpoint(marker), "run", "continue"]);
    assert_contains(&session.sync(), "ブレークポイントで停止:");
    session
}

fn running_target_breakpoint(marker: &str) -> String {
    let line = include_str!("../examples/watch_running_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1;
    format!("break watch_running_target.c:{line}")
}

/// TC-WP-21: 既に動いているスレッドにも `watch` が反映される。設定のために
/// 一瞬止めたことは、停止として報告されない。
#[test]
fn watchpoint_applies_to_threads_that_are_already_running() {
    let mut session = stop_in_running_target(&[], "/* writers are running */");
    session.send(&["watch shared"]);
    for (old, new) in [(0, 1), (1, 2), (2, 3)] {
        let out = output_of(&mut session, &["continue"]);
        assert_count(&out, "がトリガーされました: shared", 1);
        assert_contains(&out, &format!("旧値 = {old:#x}\n  新値 = {new:#x}\n"));
    }
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    assert_not_contains(&session.finish(), "SIGSTOP");
}

/// TC-WP-22: `delete` は動作中のスレッドにも反映され、枠を別の変数に
/// 使い回しても、以前の変数への書き込みでは停止しない。
#[test]
fn deleting_a_watchpoint_applies_to_running_threads() {
    let mut session = stop_in_running_target(&[], "/* writers are running */");
    let out = output_of(
        &mut session,
        &["watch shared", "delete 2", "watch turn", "continue"],
    );
    // 停止中の `turn = 1` の後、3つのスレッドが順に書き換える。
    assert_contains(&out, "がトリガーされました: turn");
    for _ in 0..3 {
        let out = output_of(&mut session, &["continue"]);
        assert_count(&out, "がトリガーされました: turn", 1);
    }
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    let out = session.finish();
    assert_not_contains(&out, "がトリガーされました: shared");
    assert_not_contains(&out, "停止 (SIGTRAP)");
    assert_not_contains(&out, "SIGSTOP");
}

/// TC-WP-23: 他のスレッドがブレークポイントに達しているときや、達する
/// 瞬間に `watch`/`delete` しても、その停止を失わず、余計な停止も増えない。
#[test]
fn pausing_threads_keeps_their_breakpoint_stops() {
    let mut session = stop_in_running_target(&[], "/* writers are running */");
    session.send(&[&running_target_breakpoint("/* tick body */")]);
    for id in 3..23 {
        session.send(&["watch shared", &format!("delete {id}")]);
    }
    session.send(&["watch shared"]);
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "ブレークポイントで停止:");
    assert_contains(&out, "tick");
    // 全スレッドの停止を消化しながら、書き込みを3回とも捕捉する。
    session.send(&["delete 2"]);
    let out = output_of(&mut session, &["continue"; 4]);
    assert_count(&out, "がトリガーされました: shared", 3);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    let out = session.finish();
    assert_not_contains(&out, "SIGSTOP");
    assert_not_contains(&out, "エラー:");
}

/// TC-WP-24: `lock` 中に設定しても、停止させているスレッドは動き出さず、
/// `unlock` した後の書き込みで停止する。
#[test]
fn watchpoint_set_while_locked_applies_after_unlock() {
    let mut session = stop_in_running_target(&[], "/* writers are running */");
    let out = output_of(
        &mut session,
        &["lock 1", "watch shared", "next", "next", "info threads"],
    );
    assert_not_contains(&out, "がトリガーされました");
    let out = output_of(&mut session, &["unlock", "continue"]);
    assert_count(&out, "がトリガーされました: shared", 1);
    let out = output_of(&mut session, &["continue"; 3]);
    assert_count(&out, "がトリガーされました: shared", 2);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    assert_not_contains(&session.finish(), "SIGSTOP");
}

/// TC-WP-25: メインスレッドが先に `pthread_exit` していても、`watch` は
/// 待ち続けずに設定でき、残りのスレッドの書き込みで停止する。
#[test]
fn watch_does_not_wait_for_an_exited_main_thread() {
    let mut session = stop_in_running_target(&["leader"], "/* lone body */");
    let out = output_of(&mut session, &["watch shared", "continue", "continue"]);
    assert_count(&out, "がトリガーされました: shared", 2);
    let out = output_of(&mut session, &["delete 2", "continue"]);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-26: 8バイトの監視に使った枠を、整列の緩い小さな幅で使い直せる。
#[test]
fn slot_can_be_reused_with_a_narrower_unaligned_width() {
    let mut session = stop_before_watched_writes();
    let out = output_of(
        &mut session,
        &["watch quad", "delete 2", "watch *&quad+1 1", "continue"],
    );
    assert_contains(&out, "ウォッチポイント 3 を ");
    assert_not_contains(&out, "エラー:");
    assert_contains(&out, "ウォッチポイント 3 がトリガーされました");
    session.send(&["quit"]);
    session.finish();
}

/// TC-WP-27: `watch`/`delete` のために止めたスレッドは、次の `continue` を
/// 待たずに動き出す。`next` で他のスレッドの終了を待つ行もまたげる。
#[test]
fn paused_threads_run_again_right_after_watch_and_delete() {
    let mut session = stop_in_running_target(&[], "/* writers are running */");
    session.send(&["watch shared", "delete 2"]);
    // `start` を抜け、3回の `pthread_join` をまたいで `return` の行まで進む。
    let out = output_of(&mut session, &["next"; 9]);
    let line = include_str!("../examples/watch_running_target.c")
        .lines()
        .position(|line| line.contains("return shared == WRITERS"))
        .expect("return line should exist")
        + 1;
    assert_contains(&out, &format!("> {line:>3}\t"));
    session.send(&["continue"]);
    session.wait_for("プロセスは終了しました (code=0)", Duration::from_secs(10));
    session.send(&["quit"]);
    assert_not_contains(&session.finish(), "SIGSTOP");
}
