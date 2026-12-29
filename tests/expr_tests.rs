//! 式評価 (`print`/`set`) (REQ-EXPR-*) の結合テスト。
//! テスト仕様書 6章 (TC-EXPR-*) 対応。
//!
//! `examples/target.c` の `add` にブレークポイントを置いて `continue` した
//! 後、`up` で `main` の呼び出し元フレームへ戻ることで、`x`/`y`/`ts`/
//! `ts_ptr`/`sa`/`sa_ptr`/`pm` がすべて初期化済みの状態で参照できるように
//! している。

#[path = "support/mod.rs"]
mod support;

use support::*;

/// `up` で `main` の呼び出し元フレームまで戻した状態でセッションを開く
/// 共通セットアップ。
fn spawn_in_main_after_add_call() -> Session {
    let target = target_struct();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break add", "run", "continue", "up"]);
    session.sync();
    session
}

/// TC-EXPR-01: レジスタ参照を16進+10進で表示する。
#[test]
fn print_register_shows_hex_and_decimal() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print $rax"]);
    let out = session.sync();
    assert_contains(&out, "$rax = 0x");
    assert_contains(&out, " (");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-02: 四則演算・ビット演算の優先順位・結合性。
#[test]
fn arithmetic_precedence_and_bitwise_operators() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print 1 + 2 * 3"]);
    assert_contains(&session.sync(), "1 + 2 * 3 = 0x0000000000000007 (7)");

    session.send(&["print (1 + 2) * 3"]);
    assert_contains(&session.sync(), "(1 + 2) * 3 = 0x0000000000000009 (9)");

    session.send(&["print 1 << 2 | 1"]);
    assert_contains(&session.sync(), "1 << 2 | 1 = 0x0000000000000005 (5)");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-03: `&<変数名>` でローカル変数の実体アドレスを取得できる。
#[test]
fn address_of_local_variable() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print &x"]);
    let out = session.sync();
    assert_contains(&out, "&x = 0x");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-03b (異常系): `&` の直後は識別子でなければならず、`&5` は
/// 構文エラーになる。
#[test]
fn address_of_literal_is_syntax_error() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print &5"]);
    let out = session.sync();
    assert_contains(&out, "エラー:");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-04: `*<addr式>` は型情報を持たない8バイト読み。
#[test]
fn deref_reads_eight_bytes_as_integer() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print *&x"]);
    let out = session.sync();
    assert_contains(&out, "*&x = 0x");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-05: `->` と `.` は同義(ポインタに `.` を使っても暗黙に
/// デリファレンスされる)。連鎖の先頭は裸の変数名でなければならないため
/// (`(*ts_ptr).a` のような括弧式は不可)、`ts_ptr` に直接 `.`/`->` の
/// 両方を試して比較する。
#[test]
fn arrow_and_dot_are_equivalent_for_struct_member_access() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print ts_ptr->a", "print ts_ptr.a"]);
    let out = session.sync();
    assert_contains(&out, "ts_ptr->a = 0");
    assert_contains(&out, "ts_ptr.a = 0");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-05b: `[]` は配列要素へアクセスでき、構造体メンバと連鎖できる。
#[test]
fn array_index_chains_with_struct_member() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print sa[1].a"]);
    let out = session.sync();
    assert_contains(&out, "sa[1].a = 0");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-06 (異常系): 不完全な式は構文エラーとして即座に報告され、
/// tdb はクラッシュしない。
#[test]
fn incomplete_expression_is_syntax_error_without_crash() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print 1 +", "print 1"]); // 直後のコマンドが実行できる = REPL 継続の確認
    let out = session.sync();
    assert_contains(&out, "エラー:");
    assert_contains(&out, "1 = 0x0000000000000001 (1)");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-06b (異常系/回帰確認): `lrpar` の既定エラー回復 (トークン挿入)
/// を無効化 (`RecoveryKind::None`) しているため、`i++` のような未対応の
/// 演算子を含む式でパニックしない(過去に発生していた既知不具合の再発
/// 防止確認)。
#[test]
fn unsupported_increment_operator_is_syntax_error_without_panic() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print x++", "print 2"]);
    let out = session.sync();
    assert_contains(&out, "エラー:");
    assert_contains(&out, "2 = 0x0000000000000002 (2)");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-07: 単一の変数から始まる連鎖の結果が構造体なら整形表示する。
#[test]
fn print_struct_variable_is_formatted() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print ts"]);
    let out = session.sync();
    assert_contains(&out, "ts = {a = 0, b = 0, c = 0}");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-07b: 配列全体も整形表示する。
#[test]
fn print_array_variable_is_formatted() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print sa"]);
    let out = session.sync();
    assert_contains(
        &out,
        "sa = {{a = 0, b = 0, c = 0}, {a = 0, b = 0, c = 0}, {a = 0, b = 0, c = 0}}",
    );

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-08: `print *<ポインタ変数>` は型情報付きで指し示す先を読む。
#[test]
fn print_deref_of_pointer_variable_shows_pointee_struct() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print *ts_ptr"]);
    let out = session.sync();
    assert_contains(&out, "*ts_ptr = {a = 0, b = 0, c = 0}");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-08b (異常系): ポインタ型でない変数への `print *<変数名>` は
/// エラーになる。
#[test]
fn print_deref_of_non_pointer_variable_errors() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print *x"]);
    let out = session.sync();
    assert_contains(&out, "エラー:");
    assert_contains(&out, "ポインタ型ではない");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-09: `print/<fmt>` で表示形式を明示指定できる。
#[test]
fn print_format_specifiers() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["print/x 255", "print/o 8", "print/t 5", "print/c 65"]);
    let out = session.sync();
    assert_contains(&out, "255 = 0xff");
    assert_contains(&out, "8 = 010");
    assert_contains(&out, "5 = 101");
    assert_contains(&out, "65 = 65 'A'");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-10: `set $<reg>=<式>` でレジスタに値を設定できる。
#[test]
fn set_register_value() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["set $rax=123", "print $rax"]);
    let out = session.sync();
    assert_contains(&out, "$rax = 0x000000000000007b (123)");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-11: `set <変数名>=<式>` でローカル変数に値を設定できる。
#[test]
fn set_local_variable_value() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["set x=99", "print x"]);
    let out = session.sync();
    assert_contains(&out, "x = 99");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-11b: `set <変数名>-><メンバ>=<式>` で構造体メンバに値を設定できる。
#[test]
fn set_struct_member_via_arrow() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["set ts_ptr->a=42", "print ts_ptr->a"]);
    let out = session.sync();
    assert_contains(&out, "ts_ptr->a = 42");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-13: `set print pretty on|off` で構造体の複数行インデント表示を
/// 切り替えられる。
#[test]
fn set_print_pretty_toggles_multiline_output() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["set print pretty on", "print ts"]);
    let out_on = session.sync();
    assert_contains(&out_on, "(struct test_struct) {");
    assert_contains(&out_on, "a = (int)0,");

    session.send(&["set print pretty off", "print ts"]);
    let out_off = session.sync();
    assert_contains(&out_off, "ts = {a = 0, b = 0, c = 0}");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-14: `set print elements <n>` は表示要素数を制限し、
/// `unlimited` で解除できる。
#[test]
fn set_print_elements_limits_array_output() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["set print elements 2", "print sa"]);
    let out = session.sync();
    assert_contains(&out, "...");

    session.send(&["set print elements unlimited", "print sa"]);
    let out2 = session.sync();
    assert_contains(
        &out2,
        "sa = {{a = 0, b = 0, c = 0}, {a = 0, b = 0, c = 0}, {a = 0, b = 0, c = 0}}",
    );

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-15: `show print` は現在の `pretty`/`elements` 設定を表示する。
#[test]
fn show_print_reports_current_settings() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["show print"]);
    let out = session.sync();
    assert_contains(&out, "print pretty: off");
    assert_contains(&out, "print elements: 200"); // 既定値

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-16: `show locals`/`show args`/`show globals` はそれぞれ
/// ローカル変数・仮引数・グローバル変数の一覧を表示する。
#[test]
fn show_locals_args_globals() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["show locals", "show args", "show globals"]);
    let out = session.sync();
    assert_contains(&out, "x = 10");
    assert_contains(&out, "y = 20");
    // main() は仮引数を取らない。
    assert_contains(&out, "仮引数はありません");
    assert_contains(&out, "グローバル変数はありません");

    session.send(&["quit"]);
    session.finish();
}

/// TC-EXPR-17: `x/<n> <addr|$reg>` はメモリを16進ダンプする。
#[test]
fn examine_memory_dumps_hex_bytes() {
    let mut session = spawn_in_main_after_add_call();
    session.send(&["x/8 $rsp"]);
    let out = session.sync();
    let dump_line = out
        .lines()
        .find(|l| l.trim_start().starts_with("0x") && l.contains(':'))
        .unwrap();
    let hex_bytes = dump_line
        .split(':')
        .nth(1)
        .unwrap()
        .split_whitespace()
        .count();
    assert_eq!(
        hex_bytes, 8,
        "expected 8 hex bytes in dump line: {dump_line}"
    );

    session.send(&["quit"]);
    session.finish();
}

fn coverage_target_stop() -> String {
    coverage_target_breakpoint("inspect initialized locals here")
}

#[test]
fn string_print_stops_at_nul_or_the_configured_byte_limit() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            &coverage_target_stop(),
            "run",
            "continue",
            "print/s text",
            "set print elements 9",
            "print /s text",
            "set print elements 0",
            "print/s text",
            "set print elements unlimited",
            "show print",
            "p/s text",
            "quit",
        ],
    );
    assert_count(&out, "text = \"coverage-test\"", 2);
    assert_contains(&out, "text = \"coverage-...\"");
    assert_contains(&out, "text = \"...\"");
    assert_contains(&out, "print elements: unlimited");
    assert_not_contains(&out, "エラー:");
}

#[test]
fn floating_point_locals_can_be_read_and_written_at_both_widths() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            &coverage_target_stop(),
            "run",
            "continue",
            "print fraction",
            "print single",
            "set fraction = 2.5",
            "set single = -1.25",
            "set print pretty on",
            "print fraction",
            "print single",
            "print &fraction",
            "quit",
        ],
    );
    for expected in [
        "fraction = 1.25",
        "single = -2.5",
        "fraction = (double)2.5",
        "single = (float)-1.25",
        "&fraction = (double *)0x",
    ] {
        assert_contains(&out, expected);
    }
    assert_not_contains(&out, "エラー:");
}

#[test]
fn multidimensional_array_read_and_write_preserve_other_elements() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            &coverage_target_stop(),
            "run",
            "continue",
            "print matrix[1][0]",
            "set matrix[1][0] = 7",
            "print matrix[1][0]",
            "print matrix[1][1]",
            "quit",
        ],
    );
    assert_contains(&out, "matrix[1][0] = 3");
    assert_contains(&out, "matrix[1][0] = 7");
    assert_contains(&out, "matrix[1][1] = 4");
    assert_not_contains(&out, "エラー:");
}

#[test]
fn byte_write_and_literal_address_dump_preserve_the_adjacent_byte() {
    let target = coverage_target();
    let mut session = Session::spawn(&target, &[]);
    session.send(&[
        &coverage_target_stop(),
        "run",
        "continue",
        "set *(&message) = 65",
        "print/x &message",
    ]);
    let out = session.sync();
    let address = out
        .lines()
        .find_map(|line| line.strip_prefix("&message = "))
        .unwrap_or_else(|| panic!("missing message address\n{out}"));
    let command = format!("x /2 {address}");
    session.send(&[&command, "print/s text", "quit"]);
    let out = session.finish();
    assert_contains(&out, ": 41 6f");
    assert_contains(&out, "text = \"Aoverage-test\"");
    assert_not_contains(&out, "エラー:");
}

#[test]
fn print_formats_reject_unsupported_values_and_keep_the_session_usable() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            "lang en",
            &coverage_target_stop(),
            "run",
            "continue",
            "print/d 15",
            "p/i -15",
            "print/o 0",
            "print/c 1",
            "print/x matrix",
            "print/z 1",
            "print/d 42",
            "quit",
        ],
    );
    for expected in ["15 = 15", "-15 = -15", "0 = 0", "1 = 1 '\\x01'", "42 = 42"] {
        assert_contains(&out, expected);
    }
    assert_count(&out, "Error:", 2);
}

#[test]
fn variable_lists_show_global_struct_members_and_typed_locals() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            &coverage_target_stop(),
            "run",
            "continue",
            "show globals",
            "show locals",
            "set print pretty on",
            "show globals",
            "show locals",
            "print matrix",
            "quit",
        ],
    );
    for expected in [
        "global_value = 17",
        "global_sample = {reading = 1.5, value = 0x",
        "fraction = 1.25",
        "global_value = (int)17",
        "reading = (double)1.5",
        "value = (int *)0x",
        "fraction = (double)1.25",
        "text = (char *)0x",
        "matrix = (int[",
    ] {
        assert_contains(&out, expected);
    }
    assert_not_contains(&out, "エラー:");
}

#[test]
fn compound_expressions_read_variables_and_pointer_indexing_after_assignment() {
    let target = target_struct();
    let out = run_script(
        &target,
        &[],
        &[
            "break target.c:30",
            "run",
            "continue",
            "set sa_ptr[1].a = 42",
            "print/d sa[1].a + x",
            "set sa_ptr = &ts",
            "set ts.a = 7",
            "print/d sa_ptr[0].a + y",
            "quit",
        ],
    );
    assert_contains(&out, "sa[1].a + x = 52");
    assert_contains(&out, "sa_ptr[0].a + y = 27");
    assert_not_contains(&out, "エラー:");
}

#[test]
fn invalid_member_index_and_aggregate_assignment_leave_locals_unchanged() {
    let out = run_script(
        &target_struct(),
        &[],
        &[
            "lang en",
            "break target.c:30",
            "run",
            "continue",
            "print x.bad",
            "print ts.missing",
            "print x[0]",
            "set ts=1",
            "print x",
            "print ts",
            "quit",
        ],
    );
    assert_contains(&out, "neither a struct nor a pointer");
    assert_contains(&out, "Member 'missing' not found");
    assert_contains(&out, "neither an array nor a pointer");
    assert_contains(&out, "Writing to this type is not supported");
    assert_contains(&out, "x = 10");
    assert_contains(&out, "ts = {a = 0, b = 0, c = 0}");
    assert_count(&out, "Error:", 4);
}

#[test]
fn arithmetic_operators_evaluate_integer_and_mixed_float_operands() {
    let out = run_script(
        &target_hello(),
        &[],
        &[
            "print/d +7 / 2",
            "print/d 7 % 3",
            "print/d ~0",
            "print/d 6 & 3",
            "print/d 6 ^ 3",
            "print/d -8 >> 2",
            "print 1.5 + 2",
            "print 3 - 1.5",
            "print 1.5 * 3",
            "print 5 / 2.0",
            "print 5.5 % 2",
            "print/d 3.75",
            "quit",
        ],
    );

    for expected in [
        "+7 / 2 = 3",
        "7 % 3 = 1",
        "~0 = -1",
        "6 & 3 = 2",
        "6 ^ 3 = 5",
        "-8 >> 2 = -2",
        "1.5 + 2 = 3.5",
        "3 - 1.5 = 1.5",
        "1.5 * 3 = 4.5",
        "5 / 2.0 = 2.5",
        "5.5 % 2 = 1.5",
        "3.75 = 3\n",
    ] {
        assert_contains(&out, expected);
    }
    assert_not_contains(&out, "エラー:");
}

#[test]
fn invalid_arithmetic_reports_errors_and_allows_the_next_expression() {
    let out = run_script(
        &target_hello(),
        &[],
        &[
            "lang en",
            "print 7 / 0",
            "print 7 % 0",
            "print 1 & 2.5",
            "print/d 2 + 3",
            "quit",
        ],
    );

    assert_contains(&out, "Division by zero");
    assert_contains(&out, "Modulo by zero");
    assert_contains(
        &out,
        "Operator '&' cannot be used with floating-point numbers",
    );
    assert_count(&out, "Error:", 3);
    assert_contains(&out, "2 + 3 = 5");
}

#[test]
fn comparisons_and_logical_operators_follow_c_precedence_and_short_circuit() {
    let target = target_hello();
    let expressions = [
        ("2 == 2", 1),
        ("2 != 2", 0),
        ("1 < 2", 1),
        ("2 <= 2", 1),
        ("3 > 2", 1),
        ("3 >= 4", 0),
        ("!0", 1),
        ("!0.5", 0),
        ("0.5 && 2", 1),
        ("0 || -2", 1),
        ("1 || missing", 1),
        ("0 && (1 / 0)", 0),
        ("1 || *0", 1),
        ("1 || 0 && 0", 1),
        ("1 + 2 < 4 == 1", 1),
        ("2 & 1 == 0", 0),
        ("9007199254740993 == 9007199254740992", 0),
        ("1 < 1.5", 1),
        ("-2 < -1", 1),
        ("1 << 2 >= 4", 1),
    ];
    let commands: Vec<String> = expressions
        .iter()
        .map(|(expr, _)| format!("print {expr}"))
        .chain(std::iter::once("quit".into()))
        .collect();
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let out = run_script(&target, &[], &commands);
    for (expr, expected) in expressions {
        assert_contains(&out, &format!("{expr} = 0x{expected:016x} ({expected})"));
    }
    assert_not_contains(&out, "エラー:");
}

/// TC-EXPR-18: 添字と要素サイズの積やアドレスが64ビットに収まらない場合は、
/// 別の要素を読み書きせずエラーにする。
#[test]
fn overflowing_array_index_is_rejected_without_touching_other_elements() {
    // int は4バイト、行 (int[2]) は8バイト。あふれた積を使うと、それぞれ
    // matrix[0][1]、matrix[0][1]、matrix[1][0] を指してしまう。
    let elements = [
        "matrix[0][4611686018427387905]",
        "matrix[0][-4611686018427387903]",
        "matrix[2305843009213693953][0]",
        "matrix[0][-2305843009213693952]",
    ];
    let mut commands = vec!["lang en".to_string(), "run".into(), coverage_target_stop()];
    commands.push("continue".into());
    for element in elements {
        commands.push(format!("print {element}"));
        commands.push(format!("set {element} = 99"));
    }
    commands.extend(["print matrix", "quit"].map(String::from));
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let out = run_script(&coverage_target(), &[], &commands);

    assert_count(&out, "Error:", 2 * elements.len());
    assert_count(
        &out,
        "Variable location or size is out of bounds",
        2 * elements.len(),
    );
    assert_contains(&out, "matrix = {{1, 2}, {3, 4}}");
}

/// TC-EXPR-19: 範囲内に収まる負の添字は、C と同じく手前の要素を指す。
#[test]
fn negative_index_refers_to_the_preceding_element() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            "lang en",
            "run",
            &coverage_target_stop(),
            "continue",
            "print matrix[1][-1]",
            "set matrix[1][-2] = 9",
            "print matrix",
            "quit",
        ],
    );

    assert_contains(&out, "matrix[1][-1] = 2");
    assert_contains(&out, "matrix = {{9, 2}, {3, 4}}");
    assert_not_contains(&out, "Error:");
}

/// TC-EXPR-20: 先頭から16MiB以上離れた要素も、配列とポインタの両方から
/// 読み書きできる。
#[test]
fn elements_beyond_16_mib_can_be_read_and_written() {
    let target = build_example("large_array_target", "large_array_target.c", &[]);
    let line = include_str!("../examples/large_array_target.c")
        .lines()
        .position(|line| line.contains("/* inspect large array */"))
        .expect("inspection line should exist")
        + 1;
    let out = run_script(
        &target,
        &[],
        &[
            "lang en",
            &format!("break large_array_target.c:{line}"),
            "run",
            "continue",
            "print values[4194303]",
            "print values[4194304]",
            "print ptr[4194304]",
            "print ptr[7999999]",
            "set values[7999999] = 42",
            "print ptr[7999999]",
            "continue",
            "quit",
        ],
    );

    assert_contains(&out, "values[4194303] = 5");
    assert_contains(&out, "values[4194304] = 6");
    assert_contains(&out, "ptr[4194304] = 6");
    assert_contains(&out, "ptr[7999999] = 7");
    assert_contains(&out, "ptr[7999999] = 42");
    // 対象プログラムも、書き換えた値を読めれば0で終了する。
    assert_contains(&out, "Process exited (code=0)");
    assert_not_contains(&out, "Error:");
}

/// `unsigned_target.c` の変数が初期化された位置で停止して `commands` を
/// 実行する。
fn at_unsigned_values(commands: &[&str]) -> String {
    let target = build_example("unsigned_target", "unsigned_target.c", &[]);
    let line = include_str!("../examples/unsigned_target.c")
        .lines()
        .position(|line| line.contains("/* inspect unsigned values */"))
        .expect("inspection line should exist")
        + 1;
    let bp = format!("break unsigned_target.c:{line}");
    let mut script = vec!["lang en", &bp, "run", "continue"];
    script.extend_from_slice(commands);
    script.push("quit");
    run_script(&target, &[], &script)
}

/// TC-EXPR-21: 符号なし64ビット変数は、最上位ビットが立っていても負に
/// ならずに表示される(構造体のメンバ・変数一覧・型名付き表示も同じ)。
#[test]
fn unsigned_64_bit_variables_are_displayed_without_a_sign() {
    let out = at_unsigned_values(&[
        "print big",
        "print half",
        "print negative",
        "print rec",
        "print rec.id",
        "set small = 18446744073709551614",
        "print small",
        "show locals",
        "set print pretty on",
        "print big",
    ]);

    assert_contains(&out, "\nhalf = 9223372036854775808\n");
    assert_contains(&out, "\nnegative = -1\n");
    assert_contains(&out, "\nrec = {id = 18446744073709551615, delta = -2}\n");
    assert_contains(&out, "\nrec.id = 18446744073709551615\n");
    assert_contains(&out, "\nsmall = 18446744073709551614\n");
    // `print` と `show locals` の両方。
    assert_count(&out, "\nbig = 18446744073709551615\n", 2);
    assert_contains(&out, "unsigned int)18446744073709551615");
    assert_not_contains(&out, "Error:");
}

/// TC-EXPR-22: 符号なし64ビットを含む比較・演算は、C と同じく符号なしで
/// 計算する。符号付きだけの演算は変わらない。
#[test]
fn unsigned_64_bit_operands_follow_c_comparison_and_arithmetic_rules() {
    let cases = [
        ("big > 1", "1"),
        ("small < half", "1"),
        ("big == negative", "1"),
        ("negative < 1", "1"),
        ("big / 2", "9223372036854775807"),
        ("big % 10", "5"),
        ("half >> 63", "1"),
        ("negative >> 63", "-1"),
        ("small - 6", "18446744073709551615"),
        ("~small", "18446744073709551610"),
        ("half | 1", "9223372036854775809"),
        ("big + 1", "0"),
    ];
    let commands: Vec<String> = cases.iter().map(|(e, _)| format!("print {e}")).collect();
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let out = at_unsigned_values(&commands);

    for (expression, expected) in cases {
        let line = out
            .lines()
            .find(|line| line.starts_with(&format!("{expression} = ")))
            .unwrap_or_else(|| panic!("{expression} is missing\n{out}"));
        assert!(line.ends_with(&format!(" ({expected})")), "{line}");
    }
    assert_not_contains(&out, "Error:");
}

/// TC-EXPR-28: 符号なし64ビットの単項マイナス・真偽の判定・小数との演算も
/// C と同じ結果になり、大きな値が負として扱われない。
#[test]
fn unsigned_64_bit_values_are_negated_tested_and_mixed_with_floats_like_c() {
    let cases = [
        ("-small", "0xfffffffffffffffb (18446744073709551611)"),
        ("-big", "0x0000000000000001 (1)"),
        ("-half", "0x8000000000000000 (9223372036854775808)"),
        ("-(small - 5)", "0x0000000000000000 (0)"),
        ("!half", "0x0000000000000000 (0)"),
        ("!(small - 5)", "0x0000000000000001 (1)"),
        ("half && 1", "0x0000000000000001 (1)"),
        ("small - 5 && 1", "0x0000000000000000 (0)"),
        ("small - 5 || big", "0x0000000000000001 (1)"),
        ("small - 5 || small - 5", "0x0000000000000000 (0)"),
        ("small * 0.5", "2.5"),
        ("half * 1.0 > 0", "0x0000000000000001 (1)"),
        (
            "half * 1.0 == 9223372036854775808.0",
            "0x0000000000000001 (1)",
        ),
    ];
    let commands: Vec<String> = cases.iter().map(|(e, _)| format!("print {e}")).collect();
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let out = at_unsigned_values(&commands);

    for (expression, expected) in cases {
        assert_contains(&out, &format!("\n{expression} = {expected}\n"));
    }
    assert_not_contains(&out, "Error:");
}

/// TC-EXPR-23: 64ビットに収まる整数リテラルは読め、収まらないものは
/// tdb を終了させずにエラーになる。
#[test]
fn integer_literals_cover_64_bits_and_larger_ones_are_rejected() {
    let out = run_script(
        &coverage_target(),
        &[],
        &[
            "lang en",
            "print 9223372036854775808",
            "print 0xffffffffffffffff",
            "print -9223372036854775808",
            "print 18446744073709551616",
            "print 0x10000000000000000",
            "break main if 1 < 99999999999999999999",
            "print 1 + 1",
            "quit",
        ],
    );

    assert_contains(&out, "(9223372036854775808)");
    assert_contains(&out, "(18446744073709551615)");
    assert_contains(&out, "(-9223372036854775808)");
    assert_count(&out, "Error:", 3);
    assert_count(&out, "does not fit in 64 bits", 3);
    assert_contains(&out, "1 + 1 = 0x0000000000000002 (2)");
}

/// TC-EXPR-24: 符号なし64ビット変数を添字に使える。`i64` を超える値は、
/// 負の添字とみなさずエラーにする。
#[test]
fn unsigned_64_bit_index_never_refers_to_a_preceding_element() {
    let out = at_unsigned_values(&[
        "print items[small - 4]",
        "print items[big]",
        "set items[big] = 99",
        "print items",
    ]);

    assert_contains(&out, "items[small - 4] = 22");
    assert_count(&out, "Error:", 2);
    assert_count(&out, "Variable location or size is out of bounds", 2);
    assert_contains(&out, "items = {11, 22}");
}

/// TC-EXPR-25: 条件付きブレークポイントでも符号なしで比較する。
#[test]
fn breakpoint_condition_compares_unsigned_64_bit_values() {
    // ループの2周目に visits が 2^63 になる。符号付きで比較すると、
    // 負とみなされて停止しない。
    let out = at_unsigned_values(&[
        "delete 1",
        "break unsigned_target.c:18 if visits >= 9223372036854775808",
        "continue",
        "print visits",
        "print i",
    ]);

    assert_count(&out, "Stopped at breakpoint:", 2);
    assert_contains(&out, "visits = 9223372036854775808\n");
    assert_contains(&out, "\ni = 1\n");
    assert_not_contains(&out, "Error:");
}

/// `wide_target.c` の変数が初期化された位置で停止して `commands` を実行する。
fn at_wide_values(commands: &[&str]) -> String {
    let target = build_example("wide_target", "wide_target.c", &[]);
    let line = include_str!("../examples/wide_target.c")
        .lines()
        .position(|line| line.contains("/* inspect wide values */"))
        .expect("inspection line should exist")
        + 1;
    let bp = format!("break wide_target.c:{line}");
    let mut script = vec!["lang en", &bp, "run", "continue"];
    script.extend_from_slice(commands);
    script.push("quit");
    run_script(&target, &[], &script)
}

/// TC-EXPR-26: `long double` を、変数・ポインタ・配列・構造体のどれからでも
/// 正しく読み書きできる。
#[test]
fn long_double_values_can_be_read_and_written() {
    let out = at_wide_values(&[
        "print positive",
        "print negative",
        "print huge",
        "print *ptr",
        "print item",
        "print positive + 1",
        "set positive = -2.5",
        "set array[1] = 0.1",
        "set item.value = 1",
        "set negative = 6",
        "print positive",
        "print ptr[1]",
        "print item",
        "continue",
    ]);

    for expected in [
        "\npositive = 1.5\n",
        "\nnegative = -0.1\n",
        "\nhuge = inf\n",
        "\n*ptr = 2.25\n",
        "\nitem = {before = 11, value = 3.5, after = 22}\n",
        "\npositive + 1 = 2.5\n",
        "\npositive = -2.5\n",
        "\nptr[1] = 0.1\n",
        "\nitem = {before = 11, value = 1, after = 22}\n",
        // 対象プログラムも、書き換えた値をすべて読めれば0で終了する。
        "Process exited (code=0)",
    ] {
        assert_contains(&out, expected);
    }
    assert_not_contains(&out, "Error:");
}

/// TC-EXPR-27: 対応していない16バイトの型は、下位8バイトだけを読み書き
/// せずエラーにする。
#[test]
fn unsupported_wide_types_are_rejected_without_partial_access() {
    let out = at_wide_values(&[
        "print integer",
        "set integer = 5",
        "print above_64_bits",
        "set above_64_bits = 1",
        "print quad",
        "set quad = 1",
        "show locals",
        // 残りの変数を期待値にして、対象プログラムに値を確認させる。
        "set positive = -2.5",
        "set array[1] = 0.1",
        "set item.value = 1",
        "set negative = 6",
        "continue",
    ]);

    assert_count(&out, "Error:", 6);
    assert_count(&out, "integer = <error: Reading and writing values", 1);
    assert_contains(&out, "type '_Float128' (16 bytes) is not supported");
    assert_contains(&out, "\nchanged = 0\n");
    assert_contains(&out, "Process exited (code=0)");
}

/// `globals_target.c` の `marker` の行にブレークポイントを設定するコマンド。
fn break_in_globals(marker: &str) -> String {
    let (file, source) = if marker == "/* line in other */" {
        ("other", include_str!("../examples/globals_other.c"))
    } else {
        ("target", include_str!("../examples/globals_target.c"))
    };
    let line = source
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1;
    format!("break globals_{file}.c:{line}")
}

fn target_globals() -> std::path::PathBuf {
    let other = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/globals_other.c");
    build_example("globals_target", "globals_target.c", &[other])
}

fn at_globals_end(commands: &[&str]) -> String {
    let breakpoint = break_in_globals("/* last line */");
    let mut script = vec![breakpoint.as_str(), "run", "continue"];
    script.extend(commands);
    script.extend(["continue", "quit"]);
    run_script(&target_globals(), &[], &script)
}

/// TC-EXPR-29: グローバル変数を、ローカル変数と同じように `print` できる。
#[test]
fn print_reads_globals_of_every_kind() {
    let cases = [
        ("total", "15"),
        ("big", "18446744073709551615"),
        ("ratio", "2.5"),
        ("point", "{x = 3, y = 1.5}"),
        ("*point_ptr", "{x = 3, y = 1.5}"),
        ("point.x", "3"),
        ("point_ptr->y", "1.5"),
        ("numbers", "{10, 20, 30, 40}"),
        ("numbers[2]", "30"),
        ("declared_first", "5"),
        ("shared_value", "40"),
        ("&total == &total", "0x0000000000000001 (1)"),
        ("total * 2 + i", "0x0000000000000024 (36)"),
    ];
    let mut commands: Vec<String> = cases.iter().map(|(e, _)| format!("print {e}")).collect();
    commands.push("print/s text".to_string());
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let out = at_globals_end(&commands);
    for (expression, expected) in cases {
        assert_contains(&out, &format!("\n{expression} = {expected}\n"));
    }
    assert_contains(&out, "\"global\"");
    assert_not_contains(&out, "エラー");
}

/// TC-EXPR-30: `set` でグローバル変数・メンバ・配列要素を書き換えられる。
#[test]
fn set_writes_globals_members_and_elements() {
    let out = at_globals_end(&[
        "set total = 70",
        "set ratio = 0.25",
        "set point_ptr->x = -8",
        "set numbers[3] = 41",
        "print ratio",
        "print point",
        "print numbers",
    ]);
    assert_contains(&out, "\nratio = 0.25\n");
    assert_contains(&out, "\npoint = {x = -8, y = 1.5}\n");
    assert_contains(&out, "\nnumbers = {10, 20, 30, 41}\n");
    assert_contains(&out, "プロセスは終了しました (code=75)");
    assert_not_contains(&out, "エラー");
}

/// TC-EXPR-31: 同じ名前の変数は、仮引数、同じファイルの `static` 変数の順に
/// 優先する。`extern` 宣言は実体の変数として扱う。
#[test]
fn globals_are_resolved_by_scope_and_file() {
    let breakpoints = [
        break_in_globals("/* line in add */"),
        break_in_globals("/* line in use_extern */"),
        break_in_globals("/* line in other */"),
    ];
    let out = run_script(
        &target_globals(),
        &[],
        &[
            &breakpoints[0],
            &breakpoints[1],
            &breakpoints[2],
            "run",
            "continue",
            "print shadowed + 0",
            "delete 1",
            "continue",
            "print shared_value",
            "print same_name",
            "print only_in_other",
            "print shadowed",
            "watch shared_value",
            "show globals",
            "continue",
            "print same_name + 0",
            "kill",
            "quit",
        ],
    );
    assert_contains(&out, "\nshadowed + 0 = 0x0000000000000001 (1)\n");
    // `print` と `show globals` の両方。
    assert_count(&out, "\nshared_value = 40\n", 2);
    assert_contains(&out, "\nonly_in_other = 9\n");
    assert_count(&out, "\nshadowed = 100\n", 2);
    assert_count(&out, "\nsame_name = 1\n", 2);
    assert_contains(&out, "\nsame_name + 0 = 0x0000000000000002 (2)\n");
    assert_count(&out, "declared_first = ", 1);
    assert_contains(&out, "ウォッチポイント 4 を shared_value");
    assert_not_contains(&out, "エラー");
}

/// TC-EXPR-32 (異常系を含む): ブレークポイントの条件式でグローバル変数を
/// 使える。見えない変数はこれまでどおりエラーになる。
#[test]
fn breakpoint_condition_can_use_globals() {
    let condition = format!("{} if total == 6", break_in_globals("/* line in add */"));
    let out = run_script(
        &target_globals(),
        &[],
        &[
            &condition,
            "run",
            "print declared_first",
            "continue",
            "print total",
            "print shadowed",
            "print i",
            "print no_such",
            "continue",
            "quit",
        ],
    );
    assert_count(&out, "ブレークポイントで停止:", 1);
    // 起動直後の、対象の関数の外で停止しているときも参照できる。
    assert_contains(&out, "\ndeclared_first = 5\n");
    assert_contains(&out, "\ntotal = 6\n");
    assert_contains(&out, "\nshadowed = 4\n");
    assert_count(&out, "エラー:", 2);
    assert_contains(&out, "変数 'i' が見つかりません");
    assert_contains(&out, "変数 'no_such' が見つかりません");
    assert_contains(&out, "プロセスは終了しました (code=20)");
}

/// TC-EXPR-33 (異常系): `x` のバイト数・アドレス・引数の数の誤りは、既定値で
/// 実行せずに理由を表示する。
#[test]
fn examine_rejects_invalid_counts_addresses_and_extra_arguments() {
    let out = run_script(
        &target_hello(),
        &[],
        &[
            "x/8 $rsp",
            "break main",
            "run",
            "continue",
            "x/abc $rsp",
            "x/ $rsp",
            "x/0 $rsp",
            "x/-1 $rsp",
            "x /8xb $rsp",
            "x/99999999999999999999 $rsp",
            "x/8 zz",
            "x 0x",
            "x/8 0x0x10",
            "x/8 0x12345678901234567",
            "x",
            "x/8",
            "x /8",
            "x/8 $rsp 10",
            "x/8 $no_such",
            "quit",
        ],
    );
    assert_count(&out, "エラー: プロセスは実行されていません", 1);
    assert_count(
        &out,
        "エラー: バイト数は1以上の整数で指定してください: '",
        6,
    );
    assert_count(&out, "エラー: アドレスの解析に失敗しました", 4);
    assert_count(&out, "使い方: x/<バイト数>", 4);
    assert_count(&out, "エラー: 不明なレジスタ: no_such", 1);
    assert_not_contains(&out, "invalid digit");
    // どれもメモリの内容は表示しない。
    assert!(
        !out.lines()
            .any(|line| line.starts_with("0x") && line[2..].contains(": ")),
        "{out}"
    );
}

/// TC-EXPR-34 (境界値): 大きなバイト数でも tdb は終了せず、読める所まで表示
/// してからエラーになる。8の倍数でない数と、省略時の16バイトも確認する。
#[test]
fn examine_prints_the_readable_part_of_a_large_range() {
    let rows = |out: &str| {
        out.lines()
            .filter(|line| line.starts_with("0x") && line.contains(": "))
            .map(|line| line.split_whitespace().count() - 1)
            .collect::<Vec<_>>()
    };
    let at_main = |command: &str| {
        run_script(
            &target_hello(),
            &[],
            &[
                "break main",
                "run",
                "continue",
                command,
                "print 1 + 1",
                "quit",
            ],
        )
    };
    let out = at_main("x/99999999999999 $rsp");
    let lengths = rows(&out);
    assert!(
        lengths.len() > 2 && lengths.iter().all(|&n| n == 8),
        "{lengths:?}"
    );
    assert_count(&out, "エラー: メモリ読み取りに失敗", 1);
    assert_contains(&out, "1 + 1 = ");

    assert_eq!(rows(&at_main("x/11 $rsp")), [8, 3]);
    assert_eq!(rows(&at_main("x /1 $rsp")), [1]);
    assert_eq!(rows(&at_main("x $rsp")), [8, 8]);
}
