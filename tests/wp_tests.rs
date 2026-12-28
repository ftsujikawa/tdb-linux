//! ウォッチポイント (REQ-WP-*) の結合テスト。テスト仕様書 3章 (TC-WP-*) 対応。

#[path = "support/mod.rs"]
mod support;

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
