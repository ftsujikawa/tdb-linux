//! メモリリーク追跡 (REQ-LEAK-*) の結合テスト。テスト仕様書 7章 (TC-LEAK-*) 対応。
//!
//! `examples/leak_target.c` は `malloc(100)` (すぐ `free`)・`malloc(200)`・
//! `calloc(10, 16)` を行い、後者2つを意図的に解放しない。glibc/ld.so が
//! 起動時に内部的に確保するメモリ等のノイズが `live`/`bad_frees` に混ざる
//! ことがある(README「実装の要点」に記載の既知の挙動)ため、本テストは
//! 「意図した2件のリークが検出されること」を確認し、ノイズの有無や総数は
//! 検証しない。

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;

/// TC-LEAK-01 / TC-LEAK-02: `leak on` を有効にした状態で最後まで実行し、
/// `leak` で確保/解放回数・未解放件数を確認できる(クラッシュしない)。
#[test]
fn leak_on_tracks_allocations_without_crashing() {
    let target = target_leak();
    let out = run_script(
        &target,
        &[],
        &["leak on", "run", "continue", "leak", "quit"],
    );

    assert_contains(&out, "メモリリーク追跡: on");
    assert_contains(&out, "確保: ");
    assert_contains(&out, "解放: ");
    assert_contains(&out, "未解放: ");
}

/// TC-LEAK-03: `leaks` は未解放のヒープ確保一覧を、確保元関数名・
/// 呼び出し位置(ファイル:行番号)付きで表示する。意図した2件
/// (`malloc(200)` at leak_target.c:23, `calloc(10,16)` at leak_target.c:24)
/// が必ず含まれる。
#[test]
fn leaks_lists_the_two_intentional_leaks_with_source_location() {
    let target = target_leak();
    let out = run_script(
        &target,
        &[],
        &["leak on", "run", "continue", "leaks", "quit"],
    );

    assert_contains(&out, "未解放のヒープ確保:");
    assert_contains(&out, "200 バイト  確保元: malloc (");
    assert_contains(&out, "leak_target.c:23)");
    assert_contains(&out, "160 バイト  確保元: calloc (");
    assert_contains(&out, "leak_target.c:24)");
}

/// TC-LEAK-04 (異常系): `leak on` していない状態での `leaks` は
/// 「追跡が無効」である旨のみを表示し、クラッシュしない。
#[test]
fn leaks_without_tracking_enabled_reports_disabled() {
    let target = target_leak();
    let out = run_script(&target, &[], &["run", "continue", "leaks", "quit"]);

    assert_contains(&out, "メモリリーク追跡は無効です");
}

/// TC-LEAK-06: `leak off` は追跡を停止し、以後のフック用ブレークポイント
/// が(ユーザーへ見える形では)残らない。
#[test]
fn leak_off_disables_tracking() {
    let target = target_leak();
    let out = run_script(&target, &[], &["leak on", "leak off", "leak", "quit"]);

    assert_contains(&out, "メモリリーク追跡: off");
}

#[test]
fn realloc_failure_preserves_the_record_and_success_replaces_it() {
    let out = run_script(
        &coverage_target(),
        &["realloc"],
        &[
            "lang en",
            "leak on",
            &coverage_target_breakpoint("inspect allocation after failed realloc"),
            &coverage_target_breakpoint("inspect fresh realloc allocation"),
            "run",
            "continue",
            "leaks",
            "continue",
            "leaks",
            "continue",
            "leaks",
            "quit",
        ],
    );
    let (before_exit, after_exit) = out
        .split_once("Process exited (code=0)")
        .unwrap_or_else(|| panic!("missing successful exit\n{out}"));
    assert_contains(before_exit, "37 bytes");
    assert_contains(before_exit, "43 bytes");
    assert_contains(after_exit, "73 bytes");
    assert_contains(after_exit, "realloc (");
    assert_not_contains(after_exit, "37 bytes");
    assert_not_contains(after_exit, "149 bytes");
    assert_not_contains(after_exit, "43 bytes");
    assert_not_contains(&out, "Error:");
}

#[test]
fn switching_leak_tracking_off_after_hooks_are_installed_preserves_user_breakpoints() {
    let out = run_script(
        &coverage_target(),
        &["realloc"],
        &[
            "lang en",
            "leak on",
            "break main",
            "break exercise_realloc",
            "run",
            "continue",
            "leak off",
            "continue",
            "continue",
            "leaks",
            "quit",
        ],
    );
    assert_count(&out, "Stopped at breakpoint:", 2);
    assert_contains(&out, "<main>");
    assert_contains(&out, "<exercise_realloc>");
    assert_contains(&out, "Process exited (code=0)");
    assert_contains(&out, "Memory leak tracking is disabled");
    assert_not_contains(&out, "Error:");
}

#[test]
fn free_after_enabling_tracking_reports_an_untracked_pointer_without_a_leak() {
    let stop = coverage_target_breakpoint("enable tracking after allocation");
    let out = run_script(
        &coverage_target(),
        &["free"],
        &[
            "lang en", "run", &stop, "continue", "leak on", "continue", "leaks", "quit",
        ],
    );

    assert_contains(&out, "Process exited (code=0)");
    assert_contains(&out, "No unfreed heap allocations (allocs: 0, frees: 0)");
    assert_contains(
        &out,
        "frees of untracked pointers (possible double-free): 1",
    );
    assert_not_contains(&out, "Error:");
}

/// `leak_target.c` の静的リンク版。`malloc`/`free` 等が実行ファイル自身の
/// シンボルになるため、実行前にアドレスが分かる。
fn static_leak_target() -> PathBuf {
    build_example("leak_target_static", "leak_target.c", &["-static"])
}

/// 静的リンクされた `target` にある関数 `name` の先頭アドレス。
fn function_address(target: &Path, name: &str) -> String {
    let output = Command::new("nm").arg(target).output().unwrap();
    assert!(output.status.success(), "nm failed for {target:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            (fields.len() == 3 && fields[2] == name).then(|| format!("0x{}", fields[0]))
        })
        .unwrap_or_else(|| panic!("{name} is missing in {target:?}"))
}

/// `leak_target.c` の `malloc(200)` を呼ぶ `call` 命令で停止させ、その戻り
/// アドレスを返す。
fn stop_at_malloc_call(session: &mut Session) -> u64 {
    session.send(&["leak on", "break leak_target.c:23", "run", "continue"]);
    let start = session.sync().len();
    session.send(&["stepi", "print $rip"]);
    let out = session.sync()[start..].to_string();
    let rip = out
        .lines()
        .find_map(|line| line.split_once("$rip = 0x"))
        .and_then(|(_, hex)| u64::from_str_radix(hex.split_whitespace().next()?, 16).ok())
        .unwrap_or_else(|| panic!("missing rip\n{out}"));
    rip + 5 // call rel32
}

/// `info breakpoints` の出力 `listing` で、2番のブレークポイントが実際に
/// 設置された状態であることを確認する。
fn assert_breakpoint_2_is_active(listing: &str) {
    let line = listing
        .lines()
        .find(|line| line.starts_with("2: 0x"))
        .unwrap_or_else(|| panic!("breakpoint 2 is missing\n{listing}"));
    assert_not_contains(line, "(未実行)");
}

/// TC-LEAK-07: ユーザーが `free` に置いたブレークポイントは、追跡用の
/// ものと重なっていても停止し、解放も記録される。`leak off` 後も残る。
#[test]
fn user_breakpoint_on_free_stops_and_survives_leak_off() {
    let target = static_leak_target();
    let free = function_address(&target, "free");
    let mut session = Session::spawn(&target, &[]);
    session.send(&["leak on", "break leak_target.c:33", "run", "continue"]);
    session.send(&[&format!("break *{free}")]);
    let start = session.sync().len();
    session.send(&["continue", "leaks"]);
    let tracked = session.sync()[start..].to_string();
    assert_count(&tracked, "ブレークポイントで停止:", 1);
    assert_contains(&tracked, "free>");
    // 停止した時点で、解放する `malloc(100)` は一覧から消えている。
    assert_not_contains(&tracked, "leak_target.c:22)");
    assert_contains(&tracked, "leak_target.c:23)");
    assert_contains(&tracked, "leak_target.c:24)");
    assert_not_contains(&tracked, "追跡外のポインタへの free");

    let start = session.sync().len();
    session.send(&[
        "leak off",
        "info breakpoints",
        "delete 2",
        "continue",
        "quit",
    ]);
    let out = session.finish()[start..].to_string();
    assert_breakpoint_2_is_active(&out);
    assert_not_contains(&out, "エラー:");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-LEAK-08: `malloc` に置いた条件付きブレークポイントの条件が成立しない
/// 間は停止せず、確保は通常どおり記録される。
#[test]
fn false_condition_on_malloc_breakpoint_does_not_disturb_tracking() {
    let target = static_leak_target();
    let malloc = function_address(&target, "malloc");
    let out = run_script(
        &target,
        &[],
        &[
            "leak on",
            "break main",
            "run",
            "continue",
            &format!("break *{malloc} if $rdi == 12345678"),
            "continue",
            "leaks",
            "quit",
        ],
    );

    assert_count(&out, "ブレークポイントで停止:", 1);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_contains(&out, "200 バイト  確保元: malloc (");
    assert_contains(&out, "leak_target.c:23)");
    assert_contains(&out, "160 バイト  確保元: calloc (");
    assert_not_contains(&out, "leak_target.c:22)");
    assert_not_contains(&out, "エラー:");
}

/// TC-LEAK-09: `malloc` の戻り先に置いたブレークポイントでも停止し、その
/// 時点で確保が記録されている。追跡後もブレークポイントは残る。
#[test]
fn user_breakpoint_on_malloc_return_address_stops_after_recording() {
    let mut session = Session::spawn(&target_leak(), &[]);
    let ret = stop_at_malloc_call(&mut session);
    let start = session.sync().len();
    session.send(&[&format!("break *{ret:#x}"), "continue", "leaks"]);
    session.send(&["info breakpoints"]);
    let out = session.sync()[start..].to_string();
    assert_contains(&out, &format!("ブレークポイントで停止: {ret:#x}"));
    assert_contains(&out, "200 バイト  確保元: malloc (");
    assert_breakpoint_2_is_active(&out);

    let start = session.sync().len();
    session.send(&["continue", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-LEAK-10: `nexti` で `malloc` の呼び出しをまたぐと、確保を記録した
/// うえで次の命令で停止する。
#[test]
fn nexti_over_malloc_records_it_and_stops_at_the_next_instruction() {
    let mut session = Session::spawn(&target_leak(), &[]);
    let ret = stop_at_malloc_call(&mut session);
    let start = session.sync().len();
    session.send(&["nexti", "print $rip", "leaks", "info breakpoints"]);
    let out = session.sync()[start..].to_string();
    assert_contains(&out, &format!("$rip = {ret:#018x}"));
    assert_contains(&out, "200 バイト  確保元: malloc (");
    // 内部で使ったブレークポイントは一覧に現れない。
    assert_not_contains(&out, "2: 0x");

    let start = session.sync().len();
    session.send(&["continue", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-LEAK-11: 追跡開始時の内部処理が使う `_start` にユーザーのブレーク
/// ポイントがあっても、そこで1回だけ停止し、続けて追跡できる。
#[test]
fn user_breakpoint_on_program_entry_stops_once_with_tracking_enabled() {
    let mut session = Session::spawn(&target_leak(), &[]);
    session.send(&["leak on", "run"]);
    let started = session.sync();
    let entry = started
        .split_once("entry=")
        .and_then(|(_, rest)| rest.split([',', ')']).next())
        .unwrap_or_else(|| panic!("missing entry\n{started}"));
    session.send(&[&format!("break *{entry}"), "continue", "continue", "leaks"]);
    session.send(&["quit"]);
    let out = session.finish();
    assert_count(&out, &format!("ブレークポイントで停止: {entry}"), 1);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_contains(&out, "leak_target.c:23)");
    assert_contains(&out, "leak_target.c:24)");
    assert_not_contains(&out, "エラー:");
}

/// TC-LEAK-12: `malloc`/`calloc` の先頭に置いたブレークポイントで停止した
/// 場合も、続けて実行すればその確保が記録され、解放とも対応付けられる。
#[test]
fn allocations_stopped_at_user_breakpoints_are_still_recorded() {
    let target = static_leak_target();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["leak on", "break main", "run", "continue"]);
    let start = session.sync().len();
    for name in ["malloc", "calloc"] {
        let address = function_address(&target, name);
        session.send(&[&format!("break *{address}")]);
    }
    // malloc(100)、malloc(200)、calloc(10, 16) の先頭で順に停止する。
    session.send(&["continue"; 3]);
    let stops = session.sync()[start..].to_string();
    assert_count(&stops, "ブレークポイントで停止:", 3);
    let start = session.sync().len();
    session.send(&["delete 2", "delete 3", "continue", "leaks", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_contains(&out, "200 バイト  確保元: malloc (");
    assert_contains(&out, "leak_target.c:23)");
    assert_contains(&out, "160 バイト  確保元: calloc (");
    assert_contains(&out, "leak_target.c:24)");
    assert_not_contains(&out, "leak_target.c:22)");
    assert_not_contains(&out, "追跡外のポインタへの free");
}

/// TC-LEAK-13: `malloc` の実行中に停止して `leak off` すると、その呼び出しの
/// 追跡はやめる。再び `leak on` すれば、以後の確保は記録される。
#[test]
fn leak_off_forgets_the_allocation_in_progress() {
    let target = static_leak_target();
    let malloc = function_address(&target, "malloc");
    let out = run_script(
        &target,
        &[],
        &[
            "leak on",
            "break leak_target.c:23",
            "run",
            "continue",
            &format!("break *{malloc}"),
            "continue",
            "stepi",
            "leak off",
            "leak on",
            "delete 2",
            "continue",
            "leaks",
            "quit",
        ],
    );
    assert_count(&out, "ブレークポイントで停止:", 2);
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_contains(&out, "leak_target.c:24)");
    assert_not_contains(&out, "leak_target.c:23)");
}

/// TC-LEAK-14: `free` の先頭で停止中にブレークポイントを削除してから再開
/// しても、同じ `free` を二重に数えて「追跡外への free」と報告しない。
#[test]
fn deleting_breakpoint_while_stopped_at_free_does_not_count_it_twice() {
    let target = static_leak_target();
    let free = function_address(&target, "free");
    for resume in [&["continue"][..], &["stepi", "continue"]] {
        let mut session = Session::spawn(&target, &[]);
        session.send(&["leak on", "break leak_target.c:33", "run", "continue"]);
        session.send(&[&format!("break *{free}"), "continue"]);
        let start = session.sync().len();
        session.send(&["delete 2"]).send(resume);
        session.send(&["leaks", "quit"]);
        let out = session.finish()[start..].to_string();
        assert_contains(&out, "プロセスは終了しました (code=0)");
        assert_not_contains(&out, "追跡外のポインタへの free");
        assert_not_contains(&out, "leak_target.c:22)");
        assert_contains(&out, "leak_target.c:23)");
    }
}

/// TC-LEAK-15: `malloc` のブレークポイントを引き継いで再実行しても停止し、
/// 確保は最初から記録し直される。追跡用のものは一覧に現れない。
#[test]
fn rerun_keeps_user_breakpoint_on_malloc_and_restarts_tracking() {
    let target = static_leak_target();
    let malloc = function_address(&target, "malloc");
    let mut session = Session::spawn(&target, &[]);
    session.send(&["leak on", "break main", "run", "continue"]);
    session.send(&[&format!("break *{malloc}"), "delete 1"]);
    session.send(&["continue"; 12]);
    let first = session.sync();
    assert_count(&first, "プロセスは終了しました (code=0)", 1);

    session.send(&["run", "info breakpoints"]);
    let listed = session.sync();
    let listing = &listed[first.len()..];
    assert_breakpoint_2_is_active(listing);
    assert_count(listing, ": 0x", 1);

    // 静的リンクでは、main より前の初期化でも何度も停止する。
    session.send(&["continue"; 60]);
    session.send(&["leaks", "quit"]);
    let all = session.finish();
    let rerun = &all[listed.len()..];
    assert_contains(rerun, "ブレークポイントで停止:");
    assert_contains(rerun, "プロセスは終了しました (code=0)");
    assert_count(rerun, "200 バイト  確保元: malloc (", 1);
    assert_count(rerun, "160 バイト  確保元: calloc (", 1);
    assert_not_contains(rerun, "leak_target.c:22)");
    assert_not_contains(rerun, "追跡外のポインタへの free");
}
