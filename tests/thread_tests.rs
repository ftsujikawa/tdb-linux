//! スレッド/マルチプロセス制御 (REQ-THR-*) の結合テスト。
//! テスト仕様書 4章 (TC-THR-*) 対応。
//!
//! 実スレッドのスケジューリング順序に依存する部分(どのスレッド番号が
//! 先に停止するか等)は環境によってばらつくため、アサーションは
//! 「特定の番号になること」ではなく「観測できるべき性質」に留める。

#[path = "support/mod.rs"]
mod support;

use std::thread;
use std::time::{Duration, Instant};
use support::*;

/// TC-THR-01 / TC-THR-02: `info threads` はメインスレッド+ワーカー
/// スレッドを一覧表示し、フォーカス中のスレッドにだけ `*` が付く。
/// 停止中スレッドの位置表示は `関数名+オフセット at file:line` 形式。
#[test]
fn info_threads_lists_threads_with_single_focus_marker() {
    let target = target_thread();
    let out = run_script(
        &target,
        &[],
        &["break worker", "run", "continue", "info threads", "quit"],
    );

    assert_contains(&out, "in worker+0x");
    assert_contains(&out, "thread_target.c:23");

    let focus_marker_lines = out
        .lines()
        .filter(|l| l.trim_start().starts_with('*'))
        .count();
    assert_eq!(
        focus_marker_lines, 1,
        "expected exactly one focused thread line\n{out}"
    );

    // メインスレッド + ワーカー2つで、番号付きの行が複数存在する。
    let numbered_lines = out
        .lines()
        .filter(|l| {
            l.trim_start()
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        })
        .count();
    assert!(
        numbered_lines >= 2,
        "expected at least 2 thread entries\n{out}"
    );
}

/// `info threads` の出力から、`*` が付いた(フォーカス中の)スレッド番号を
/// 取り出す。
fn focused_thread_id(info_threads_output: &str) -> String {
    info_threads_output
        .lines()
        .find(|l| l.trim_start().starts_with('*'))
        .and_then(|l| {
            l.trim_start()
                .trim_start_matches('*')
                .trim()
                .split(':')
                .next()
        })
        .expect("could not find focused thread id in info threads output")
        .to_string()
}

/// TC-THR-03: 停止中のスレッドへは `thread <n>` でフォーカスを切り替えられる。
///
/// どのスレッド番号が最初に `worker` へ到達するかはスケジューリングに
/// 依存するため、2回に分けて別プロセスを起動して番号を使い回すのではなく、
/// 同一セッション内で `info threads` の結果を読み取ってから、その番号を
/// 使って `thread <n>` を送る(`Session::sync` で同期を取る)。
#[test]
fn thread_switch_to_currently_stopped_thread_succeeds() {
    let target = target_thread();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break worker", "run", "continue", "info threads"]);
    let out = session.sync();
    let focused_id = focused_thread_id(&out);

    let switch_cmd = format!("thread {focused_id}");
    session.send(&[switch_cmd.as_str()]);
    let out2 = session.sync();
    assert_contains(&out2, "に切り替えました");

    session.send(&["quit"]);
    let final_out = session.finish();
    assert_not_contains(&final_out, "エラー:");
}

/// `info threads` の出力から、位置表示が `(?)`(= 現在 ptrace 停止中でなく
/// バックグラウンドで動作中)になっている行の番号を1つ取り出す。
fn a_background_thread_id(info_threads_output: &str) -> Option<String> {
    info_threads_output
        .lines()
        .find(|l| l.contains("(?)"))
        .and_then(|l| {
            l.trim_start()
                .trim_start_matches('*')
                .trim()
                .split(':')
                .next()
                .map(str::to_string)
        })
}

/// TC-THR-04 (異常系): バックグラウンドで動作中(停止していない)スレッド
/// へは切り替えられない。
///
/// メインスレッドは、`pthread_create` (`clone(2)`) 由来の ptrace イベント
/// をまだ読み飛ばしていない間、実際にはバックグラウンドで動いていなくても
/// 一時的に「停止中」に見えることがある(そのイベントは次の `continue` が
/// 処理するまで tdb 側で汲み取られないため)。そのため `continue` を
/// 重ねながら `info threads` の `(?)` 表示(=バックグラウンド動作中)を
/// 探す。
#[test]
fn thread_switch_to_running_thread_is_rejected() {
    let target = target_thread();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break worker", "run", "continue"]);

    // 初回停止直後は保留中の clone イベントの都合で全スレッドが一時的に
    // 「停止中」に見えることがあるため、`continue` を重ねながら探す。
    let mut found: Option<String> = None;
    let mut last_out = String::new();
    for _ in 0..4 {
        session.send(&["continue", "info threads"]);
        last_out = session.sync();
        if let Some(id) = a_background_thread_id(&last_out) {
            found = Some(id);
            break;
        }
    }
    let Some(bg_id) = found else {
        session.send(&["quit"]);
        session.finish();
        panic!("no background (\"(?)\") thread found after retries\n{last_out}");
    };

    let switch_cmd = format!("thread {bg_id}");
    session.send(&[switch_cmd.as_str()]);
    let out2 = session.sync();
    assert_contains(&out2, "現在停止していません");

    session.send(&["quit"]);
    session.finish();
}

/// `info threads` の出力から、既知の全スレッド番号を取り出す
/// (先頭が `*` またはそのまま数字で始まる行)。
fn known_thread_ids(info_threads_output: &str) -> Vec<String> {
    info_threads_output
        .lines()
        .filter_map(|l| {
            let trimmed = l.trim_start().trim_start_matches('*').trim_start();
            let id: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            (!id.is_empty() && trimmed[id.len()..].starts_with(':')).then_some(id)
        })
        .collect()
}

/// TC-THR-05: `thread apply all <cmd>` は既知の全スレッドへ順にフォーカス
/// を切り替えながらコマンドを実行する。
///
/// 2つ目のワーカースレッドの `pthread_create` がまだ実行されていない
/// タイミングでは `info threads` に現れるスレッド数が2つのこともあるため、
/// 期待するスレッド番号の集合は固定値 (1〜3) ではなく、直前の
/// `info threads` の結果から動的に求める。各スレッドは、その時点で
/// ptrace 停止中なら `スレッド <n>:` ヘッダに続けて `backtrace` の結果を、
/// そうでなければスキップメッセージを出す。
#[test]
fn thread_apply_all_runs_backtrace_on_every_known_thread() {
    let target = target_thread();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break worker", "run", "continue", "info threads"]);
    let out = session.sync();
    let ids = known_thread_ids(&out);
    assert!(!ids.is_empty(), "expected at least one known thread\n{out}");

    session.send(&["thread apply all backtrace"]);
    let out2 = session.sync();

    for id in &ids {
        let header = format!("スレッド {id}:");
        let skipped = format!("スレッド {id} をスキップしました");
        assert!(
            out2.contains(&header) || out2.contains(&skipped),
            "expected thread {id} to be either applied or skipped\n{out2}"
        );
    }
    // 停止中のスレッドについては実際に backtrace の #0 フレームが出る。
    assert_contains(&out2, "#0  0x");

    session.send(&["quit"]);
    session.finish();
}

/// TC-THR-06 / TC-THR-07: 現在フォーカス中の
/// (停止している)スレッドをロックし、解除できる。番号の決定方法は
/// `thread_switch_to_currently_stopped_thread_succeeds` と同様、同一
/// セッション内での同期読み取りによる。
#[test]
fn lock_currently_stopped_thread_then_unlock() {
    let target = target_thread();
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break worker", "run", "continue", "info threads"]);
    let out = session.sync();
    let focused_id = focused_thread_id(&out);

    let lock_cmd = format!("lock {focused_id}");
    session.send(&[lock_cmd.as_str(), "unlock"]);
    let out2 = session.sync();
    assert_contains(&out2, "をロックしました");
    assert_contains(&out2, "スレッドロックを解除しました");

    session.send(&["quit"]);
    session.finish();
}

/// TC-THR-08: `fork(2)` 由来の子プロセスが自動検出され `[プロセス]` の
/// 印が付く。子プロセスが終了してもセッションは継続する。
#[test]
fn fork_child_process_is_tracked_and_reported_on_exit() {
    let target = target_fork();
    let out = run_script(
        &target,
        &[],
        &[
            "break work",
            "run",
            "continue",
            "continue",
            "info threads",
            "continue",
            "quit",
        ],
    );

    assert_contains(&out, "[プロセス]");
    assert_contains(&out, "が終了しました (code=0)]");
}

#[test]
fn unknown_thread_commands_preserve_focus_and_allow_locking_by_tid() {
    let mut session = Session::spawn(&coverage_target(), &[]);
    session.send(&["lang en", "run", "info threads"]);
    let stopped = session.sync();
    let focus = stopped
        .lines()
        .find(|line| line.trim_start().starts_with('*'))
        .expect("missing focused thread");
    let id = focused_thread_id(&stopped);
    let tid = focus
        .split_once(':')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("missing OS thread ID in {focus}"));
    let lock_by_tid = format!("lock {tid}");

    session.send(&[
        "run",
        "thread 0",
        "lock 0",
        "unlock",
        &lock_by_tid,
        "info threads",
        "unlock",
        "continue",
        "quit",
    ]);
    let out = session.finish();
    assert_contains(&out, "The process is already running");
    assert_count(&out, "Thread 0 does not exist", 2);
    assert_contains(&out, "No thread is currently locked");
    assert_contains(&out, &format!("Locked to thread {id} (tid {tid})"));
    assert_contains(&out, "[locked]");
    assert_contains(&out, "Thread lock released");
    assert_contains(&out, "Process exited (code=0)");
    assert_count(&out, "Error:", 3);
}

/// ワーカー2つがどちらも `tick` のブレークポイントで停止し、片方だけが
/// 報告済み(フォーカス中)の状態にする。もう片方は `int3` 実行直後の、
/// tdb がまだ報告していない停止のまま残る。フォーカス中のスレッド番号と、
/// もう片方のスレッド番号を返す。
fn stop_both_workers_in_tick() -> (Session, String, String) {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let mut session = Session::spawn(&target, &[]);
    session.send(&["break tick", "run", "continue"]);
    session.sync();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let before = session.sync().len();
        session.send(&["info threads"]);
        let listing = session.sync()[before..].to_string();
        let in_tick: Vec<&str> = listing.lines().filter(|l| l.contains(" in tick")).collect();
        if in_tick.len() == 2 {
            let focused = focused_thread_id(&listing);
            let held = known_thread_ids(&in_tick.join("\n"))
                .into_iter()
                .find(|id| *id != focused)
                .expect("the other worker should be listed");
            return (session, focused, held);
        }
        assert!(
            Instant::now() < deadline,
            "both workers should stop in tick\n{listing}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

/// `print id` の結果(停止するたびに1つ)を出力順に取り出す。
fn printed_ids(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter_map(|l| l.strip_prefix("id = "))
        .collect()
}

/// TC-THR-09: `lock` 中はロック対象だけが進み、`unlock` すると、`int3`
/// 実行直後で保留されていたスレッドも命令境界を保ったまま再開して、
/// 最後まで正しく実行される。
#[test]
fn unlock_resumes_thread_held_right_after_breakpoint() {
    let (mut session, focused, held) = stop_both_workers_in_tick();
    let start = session.sync().len();
    session.send(&[
        "print id",
        &format!("lock {focused}"),
        "continue",
        "print id",
        "continue",
        "print id",
        "info threads",
    ]);
    let locked = session.sync()[start..].to_string();
    // ロック対象の3回の呼び出しだけが続けて報告される。
    let ids = printed_ids(&locked);
    assert_eq!(ids.len(), 3, "{locked}");
    assert!(ids.iter().all(|id| *id == ids[0]), "{locked}");
    let held_line = locked
        .lines()
        .find(|l| l.trim_start().starts_with(&format!("{held}:")))
        .unwrap_or_else(|| panic!("held thread is missing\n{locked}"));
    assert_contains(held_line, " in tick");

    // 解除後にどのスレッドが何回報告されるかは、動作中のスレッドが
    // 一時的に外されたブレークポイントを通り抜けることがあるため一定しない。
    // 終了コード 0 は、両スレッドが全ての呼び出しを正しく実行した証拠になる。
    let start = session.sync().len();
    session.send(&["unlock"]);
    session.send(&["continue"; 10]);
    session.send(&["quit"]);
    let released = session.finish()[start..].to_string();
    assert_contains(&released, "スレッドロックを解除しました");
    assert_contains(&released, "プロセスは終了しました (code=0)");
    assert_not_contains(&released, "SIGSEGV");
}

/// TC-THR-10: ロック対象のスレッドが終了するとロックは自動的に解除され、
/// 保留されていたスレッドが再開する。
#[test]
fn lock_is_released_when_locked_thread_exits() {
    let (mut session, focused, _) = stop_both_workers_in_tick();
    let start = session.sync().len();
    session.send(&[&format!("lock {focused}")]);
    // `unlock` は送らない。自動解除されなければ、もう片方のスレッドが
    // 保留されたままになり、プロセスは終了コード 0 で終了できない。
    session.send(&["continue"; 10]);
    session.send(&["quit"]);
    let out = session.finish()[start..].to_string();
    assert_contains(&out, "をロックしました");
    assert_contains(&out, "プロセスは終了しました (code=0)");
    assert_not_contains(&out, "SIGSEGV");
}

/// TC-THR-11: スレッド関数の最後の行で `step`/`next` すると、libc 側に
/// 戻った所で停止し、続けて最後まで実行できる。
#[test]
fn line_steps_off_thread_function_end_stop_without_error() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let end = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("return NULL;"))
        .expect("worker should return NULL")
        + 2;
    for command in ["step", "next"] {
        let mut session = Session::spawn(&target, &[]);
        session.send(&[&format!("break lock_target.c:{end}"), "run", "continue"]);
        let start = session.sync().len();
        session.send(&[command, command, "info threads"]);
        let stepped = session.sync()[start..].to_string();
        assert_not_contains(&stepped, "エラー:");
        assert!(
            stepped
                .lines()
                .any(|l| l.starts_with('*') && l.contains(" in ??")),
            "should stop outside the thread function\n{stepped}"
        );
        session.send(&["continue"; 5]);
        session.send(&["quit"]);
        assert_contains(&session.finish(), "プロセスは終了しました (code=0)");
    }
}

/// TC-THR-12: 未報告のまま別スレッドが停止しているブレークポイントを
/// `delete` しても、そのスレッドは元の命令から正しく再開する。
#[test]
fn deleting_breakpoint_realigns_thread_stopped_on_it() {
    // `lock` 中は、もう片方の停止が tdb 内部で検出済みの状態になる。
    for locked in [false, true] {
        let (mut session, focused, held) = stop_both_workers_in_tick();
        if locked {
            session.send(&[&format!("lock {focused}"), "continue"]);
        }
        let start = session.sync().len();
        session.send(&["delete 1", "info threads"]);
        let listing = session.sync()[start..].to_string();
        // 停止位置は、1バイトずれずにブレークポイントのあった行を指す。
        let held_line = listing
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{held}:")))
            .unwrap_or_else(|| panic!("held thread is missing\n{listing}"));
        let focused_line = listing.lines().find(|l| l.starts_with('*')).unwrap();
        let location = |line: &str| line.split_once('(').unwrap().1.to_string();
        assert!(
            location(focused_line).starts_with(location(held_line).trim_end()),
            "{listing}"
        );

        if locked {
            session.send(&["unlock"]);
        }
        session.send(&["continue", "quit"]);
        let out = session.finish()[start..].to_string();
        assert_not_contains(&out, "停止 (SIGTRAP)");
        assert_contains(&out, "プロセスは終了しました (code=0)");
    }
}

/// TC-THR-13: `nexti`/`next`/`up` が内部で使う一時ブレークポイントや、その
/// 後に `delete` したブレークポイントで別スレッドが停止していても、対象
/// プログラムは壊れずに最後まで実行される。
#[test]
fn temporary_breakpoints_do_not_corrupt_other_threads() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let line = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("return NULL;"))
        .expect("worker should return NULL")
        + 1;
    for command in ["nexti", "next", "up"] {
        let mut session = Session::spawn(&target, &[]);
        session.send(&[&format!("break lock_target.c:{line}"), "run", "continue"]);
        session.sync();
        // もう片方のワーカーが同じ場所に達するのを待つ。
        session.wait_millis(60);
        session.send(&[command; 6]);
        session.send(&["delete 1"]);
        session.send(&["continue"; 10]);
        session.send(&["quit"]);
        let out = session.finish();
        assert_not_contains(&out, "SIGILL");
        assert_not_contains(&out, "SIGSEGV");
        assert_contains(&out, "プロセスは終了しました (code=0)");
    }
}

/// TC-THR-14 (異常系): `lock` 中は、停止中のスレッドでもロック対象以外へは
/// 切り替えられない。フォーカスとロックはそのまま残る。
#[test]
fn switching_away_from_a_locked_thread_is_rejected() {
    let (mut session, focused, held) = stop_both_workers_in_tick();
    let start = session.sync().len();
    session.send(&[
        &format!("lock {focused}"),
        &format!("thread {held}"),
        "info threads",
    ]);
    let rejected = session.sync()[start..].to_string();
    assert_count(&rejected, "エラー:", 1);
    assert_contains(
        &rejected,
        "スレッドがロックされているため切り替えできません",
    );
    assert_eq!(focused_thread_id(&rejected), focused, "{rejected}");

    // ロック対象自身への切り替えはできる。
    let start = session.sync().len();
    session.send(&[&format!("thread {focused}"), "delete 1", "unlock"]);
    session.send(&["continue", "quit"]);
    let out = session.finish()[start..].to_string();
    assert_not_contains(&out, "エラー:");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-THR-15 (異常系): 存在しない番号や番号の無い `thread`/`lock` は、
/// 起動前でもプロセス終了後でもエラーか使い方の表示になる。
#[test]
fn invalid_thread_numbers_are_reported_in_every_process_state() {
    let commands = ["thread 99", "lock 99", "thread", "thread abc", "lock"];
    let mut script = Vec::new();
    script.extend(commands);
    script.push("run");
    script.extend(commands);
    script.push("continue");
    script.extend(commands);
    script.push("quit");
    let target = build_example("break_target", "break_target.c", &[]);
    let out = run_script(&target, &[], &script);

    assert_count(&out, "エラー: スレッド 99 は存在しません", 6);
    assert_count(&out, "エラー:", 6);
    assert_count(&out, "使い方: thread <スレッド番号>", 6);
    assert_count(&out, "使い方: lock <スレッド番号>", 3);
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// `create_target.c` で `marker` を含む行の番号。
fn create_target_line(marker: &str) -> usize {
    include_str!("../examples/create_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1
}

/// `create_target.c` を起動し、`marker` の行で停止する。
fn stop_in_create_target(args: &[&str], marker: &str) -> Session {
    let target = build_example("create_target", "create_target.c", &["-pthread"]);
    let mut session = Session::spawn(&target, args);
    let breakpoint = format!("break create_target.c:{}", create_target_line(marker));
    session.send(&[&breakpoint, "run", "continue"]);
    assert_contains(&session.sync(), "ブレークポイントで停止:");
    session
}

fn output_of(session: &mut Session, commands: &[&str]) -> String {
    let start = session.sync().len();
    session.send(commands);
    session.sync()[start..].to_string()
}

/// TC-THR-16: `pthread_create` と `pthread_join` を `step`/`next` で1行ずつ
/// またげる。新しいスレッドはすぐに動き出し、別のスレッドがさらに作った
/// スレッドを待つ場合も固まらない。
#[test]
fn stepping_over_thread_creation_and_join_stops_at_each_line() {
    let first = create_target_line("/* first line */");
    for command in ["step", "next"] {
        let mut session = stop_in_create_target(&[], "/* first line */");
        for line in first + 1..=first + 4 {
            let out = output_of(&mut session, &[command]);
            assert_contains(&out, &format!("create_target.c:{line}\n"));
            assert_contains(&out, &format!("\n> {line:>3}\t"));
            assert_not_contains(&out, "予期しない wait 状態");
        }
        // 2つのワーカーがどちらも動き終えている。
        let out = output_of(&mut session, &["continue"]);
        assert_contains(&out, "プロセスは終了しました (code=2)");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-THR-17: `fork` と `system` を `next` でまたげる。子は `next` の一時
/// ブレークポイントで停止せずに終了し、それを待つ親も固まらない。
#[test]
fn next_over_fork_and_system_lets_the_children_run() {
    let mut session = stop_in_create_target(&["fork"], "/* first line of processes */");
    let out = output_of(&mut session, &["next"]);
    let line = create_target_line("if (child == 0)");
    assert_contains(&out, &format!("create_target.c:{line}\n"));

    // SIGCHLD でも停止するため、`next` の回数は決まらない。
    let mut out = String::new();
    for _ in 0..60 {
        out = output_of(&mut session, &["next"]);
        if session.sync().contains("が終了しました (code=4)") {
            break;
        }
    }
    assert_contains(&out, "が終了しました (code=4)");
    assert_count(&session.sync(), "が終了しました (code=3)", 1);
    session.send(&["continue", "continue"]);
    session.wait_for("プロセスは終了しました (code=4)", Duration::from_secs(10));
    session.send(&["quit"]);
    let out = session.finish();
    assert_not_contains(&out, "PtraceEvent");
    assert_not_contains(&out, "停止 (SIGTRAP)");
}

/// TC-THR-18: `lock` 中に `next` で作ったスレッドは止めたままにし、`unlock`
/// すると動き出す。
#[test]
fn thread_created_by_next_while_locked_waits_for_unlock() {
    let mut session = stop_in_create_target(&[], "/* first line */");
    let out = output_of(&mut session, &["lock 1", "next", "info threads"]);
    let line = create_target_line("/* first line */") + 1;
    assert_contains(&out, &format!("\n> {line:>3}\t"));
    let listed = out
        .lines()
        .filter(|line| line.contains(": "))
        .collect::<Vec<_>>();
    // 停止しているので、位置が `?` にならない。
    assert!(
        listed
            .iter()
            .any(|line| line.starts_with("  2: ") && !line.contains("(?)")),
        "{out}"
    );

    let out = output_of(&mut session, &["unlock", "next"]);
    assert_contains(&out, &format!("create_target.c:{}\n", line + 1));
    session.send(&["continue"]);
    session.wait_for("プロセスは終了しました (code=2)", Duration::from_secs(10));
    session.send(&["quit"]);
    session.finish();
}

/// TC-THR-19: `pthread_join` を `step`/`next` でまたぐ間に、待っている相手の
/// スレッドがブレークポイントで停止したら、フォーカスを移して報告する。
/// 短い呼び出しは、別のスレッドが停止していても中断しない。
#[test]
fn stop_in_the_joined_thread_interrupts_step_and_next() {
    let first = create_target_line("/* first line */");
    for command in ["step", "next"] {
        let mut session = stop_in_create_target(&[], "/* first line */");
        let out = output_of(&mut session, &["break worker", command]);
        assert_contains(&out, &format!("create_target.c:{}\n", first + 1));
        assert_not_contains(&out, "ブレークポイントで停止:");

        let out = output_of(&mut session, &[command, "info threads"]);
        assert_count(&out, "ブレークポイントで停止:", 1);
        assert_contains(&out, "<worker>");
        assert_eq!(focused_thread_id(&out), "2", "{out}");

        // 移った先のスレッドで、そのまま行単位の実行を続けられる。
        let out = output_of(&mut session, &["next", "print arg"]);
        assert_not_contains(&out, "エラー:");
        assert_contains(&out, "return arg;");
        assert_contains(&out, "arg = ");

        // 中断した `next` の戻り先では停止しない。
        let out = output_of(&mut session, &["delete 2", "continue"]);
        assert_contains(&out, "プロセスは終了しました (code=2)");
        assert_not_contains(&out, "で停止:");
        assert_not_contains(&out, "SIGTRAP");
        session.send(&["quit"]);
        session.finish();
    }
}

/// TC-THR-20: 待っている相手のスレッドが、条件の成立しないブレークポイントを
/// 通っても、`next` は固まらず中断もしない。
#[test]
fn false_condition_in_the_joined_thread_does_not_interrupt_next() {
    let mut session = stop_in_create_target(&[], "/* first line */");
    let line = create_target_line("/* first line */");
    let out = output_of(&mut session, &["break worker if arg == 9", "next", "next"]);
    assert_contains(&out, &format!("create_target.c:{}\n", line + 2));
    let out = output_of(&mut session, &["info threads", "next", "next", "continue"]);
    assert_eq!(focused_thread_id(&out), "1", "{out}");
    assert_not_contains(&out, "で停止:");
    assert_contains(&out, "プロセスは終了しました (code=2)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-THR-21: 待っている相手のスレッドが、`next` の戻り先と同じ場所を通っても
/// 固まらない。フォーカス中のスレッドが戻った時点で次の行に進む。
#[test]
fn joined_thread_passing_the_same_return_address_does_not_block_next() {
    let mut session = stop_in_create_target(&["shared"], "/* shared call */");
    let line = create_target_line("/* shared call */");
    let out = output_of(&mut session, &["delete 1", "next", "info threads"]);
    assert_contains(&out, &format!("create_target.c:{}\n", line + 1));
    assert_eq!(focused_thread_id(&out), "1", "{out}");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスは終了しました (code=4)");
    session.send(&["quit"]);
    session.finish();
}

/// TC-THR-22: `next` で待っている相手のスレッドのウォッチポイントと
/// シグナルによる停止も、フォーカスを移して報告する。
#[test]
fn watchpoint_and_signal_in_the_joined_thread_are_reported_by_next() {
    let mut session = stop_in_create_target(&[], "/* first line */");
    let out = output_of(
        &mut session,
        &["watch count", "next", "next", "info threads"],
    );
    assert_contains(&out, "新値 = 0x1");
    assert_eq!(focused_thread_id(&out), "2", "{out}");
    let out = output_of(&mut session, &["delete 2", "continue"]);
    assert_contains(&out, "プロセスは終了しました (code=2)");
    session.send(&["quit"]);
    session.finish();

    let mut session = stop_in_create_target(&["signal"], "/* join raiser */");
    let out = output_of(&mut session, &["next", "info threads"]);
    assert_contains(&out, "シグナル SIGUSR1 を受信して停止しました");
    assert_eq!(focused_thread_id(&out), "2", "{out}");
    let out = output_of(&mut session, &["continue"]);
    assert_contains(&out, "プロセスはシグナル SIGUSR1 で終了しました");
    session.send(&["quit"]);
    session.finish();
}

/// TC-THR-23: 新しく作ったスレッドの初回停止がまだ処理されていないうちに
/// `lock` して `unlock` すると、そのスレッドのブレークポイントで止まり、
/// クラッシュせずに最後まで実行できる。初回停止を先に受け取らずに再開すると、
/// ブレークポイントの停止を初回停止と取り違えて `rip` を戻さずに再開し、
/// SIGSEGV になっていた。
#[test]
fn unlock_before_new_thread_first_stop_keeps_breakpoint_trap() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let create = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("pthread_create(&threads[i]"))
        .expect("create line should exist")
        + 1;
    // 1回の実行は確実ではないため、別々の実行を3回繰り返す。
    for _ in 0..3 {
        let mut session = Session::spawn(&target, &[]);
        session.send(&[
            "break worker",
            &format!("break lock_target.c:{create}"),
            "run",
            "continue",
            "continue",
            "lock 2",
            "unlock",
            "continue",
            "continue",
            "continue",
            "continue",
            "continue",
            "quit",
        ]);
        let out = session.finish();
        assert_not_contains(&out, "SIGSEGV");
        assert_contains(&out, "<worker>");
        assert_contains(&out, "プロセスは終了しました (code=0)");
    }
}

/// TC-THR-24: フォーカスを別のスレッドに移した後の `continue` で、報告済みで
/// 停止したままの他のスレッドも再開する(GDB と同様)。再開しないと、
/// そのスレッドを待つスレッドが固まる(`lock_target` のバリアで待ち続ける)。
#[test]
fn continue_after_switching_focus_resumes_other_reported_threads() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let create = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("pthread_create(&threads[i]"))
        .expect("create line should exist")
        + 1;
    let mut session = Session::spawn(&target, &[]);
    session.send(&[
        "break worker",
        &format!("break lock_target.c:{create}"),
        "run",
        "continue",
        "continue",
        "info threads",
        "thread 2",
        "continue",
        "continue",
        "continue",
        "continue",
        "continue",
        "quit",
    ]);
    let out = session.finish();
    assert_not_contains(&out, "SIGSEGV");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-THR-25: `next` で報告した停止のスレッドも、報告済みとして扱う。
/// フォーカスを移した後の `continue` でそのスレッドを再開しないと、
/// そのスレッドを待つスレッドが固まる(`lock_target` のバリアで待ち続ける)。
#[test]
fn continue_resumes_thread_whose_stop_was_reported_by_next() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let join = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("pthread_join(threads[i]"))
        .expect("join line should exist")
        + 1;
    let mut session = Session::spawn(&target, &[]);
    session.send(&[
        "break worker",
        &format!("break lock_target.c:{join}"),
        "run",
        "continue",
        "thread 2",
        "next",
        "thread 1",
        "delete 1",
        "delete 2",
        "continue",
        "continue",
        "continue",
        "quit",
    ]);
    let out = session.finish();
    assert_not_contains(&out, "SIGSEGV");
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-THR-26: 報告済みで停止しているほかのスレッドは、`step` や `next` でも
/// 再開する。デバッグ情報のない関数(`pthread_barrier_wait`)に `step` で入り、
/// その中でほかのスレッドを待つ場合に、そのスレッドを止めたままにすると固まる。
#[test]
fn step_into_undebugged_call_resumes_other_reported_threads() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    // 実行ごとにタイミングが変わるため、同じ手順を繰り返す。相対パスで起動する
    // と、固まる頻度が上がる(テストは CARGO_MANIFEST_DIR で実行される)。
    let relative = target
        .strip_prefix(env!("CARGO_MANIFEST_DIR"))
        .expect("fixture should be under the manifest dir")
        .to_path_buf();
    let join = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("pthread_join(threads[i]"))
        .expect("join line should exist")
        + 1;
    for _ in 0..24 {
        let mut session = Session::spawn(&relative, &[]);
        session.send(&[
            "break worker",
            &format!("break lock_target.c:{join}"),
            "run",
            "continue",
            "continue",
            "thread 2",
            "next",
            "step",
            "delete 1",
            "delete 2",
            "continue",
            "continue",
            "continue",
            "continue",
            "quit",
        ]);
        let out = session.finish();
        assert_not_contains(&out, "SIGSEGV");
        assert_contains(&out, "プロセスは終了しました (code=0)");
    }
}

/// TC-THR-27: `lock` したスレッドが、まだ報告していないブレークポイントの
/// ヒットで止まっていても、そのヒットを報告してから `unlock` する。報告せずに
/// 踏み越えると、`unlock` 後の `continue` でヒットが失われ、`worker` が
/// 2回ヒットするはずなのに1回しか報告されない。
#[test]
fn lock_reports_unreported_breakpoint_hit_of_locked_thread() {
    let target = build_example("lock_target", "lock_target.c", &["-pthread"]);
    let create = include_str!("../examples/lock_target.c")
        .lines()
        .position(|line| line.contains("pthread_create(&threads[i]"))
        .expect("create line should exist")
        + 1;
    // ヒットが失われるのは実行ごとのタイミングによるため、12回の別々の実行で行う。
    for _ in 0..12 {
        let mut session = Session::spawn(&target, &[]);
        session.send(&[
            "break worker",
            &format!("break lock_target.c:{create}"),
            "run",
            "continue",
            "continue",
            "lock 2",
            "unlock",
            "continue",
            "continue",
            "continue",
            "continue",
            "continue",
            "continue",
            "continue",
            "quit",
        ]);
        let out = session.finish();
        assert_count(&out, "<worker>", 2);
        assert_not_contains(&out, "SIGSEGV");
        assert_contains(&out, "プロセスは終了しました (code=0)");
    }
}
