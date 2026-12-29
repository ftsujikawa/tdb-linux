//! デバッグ対象が受けたシグナルの報告と受け渡し (REQ-EXEC-13) の結合テスト。
//! テスト仕様書 1章 (TC-EXEC-36〜) 対応。

#[path = "support/mod.rs"]
mod support;

use support::*;

const STOPPED_BY_USR1: &str = "シグナル SIGUSR1 を受信して停止しました";

fn line_of(marker: &str) -> usize {
    include_str!("../examples/signal_target.c")
        .lines()
        .position(|line| line.contains(marker))
        .expect("marker line should exist")
        + 1
}

fn break_at(marker: &str) -> String {
    format!("break signal_target.c:{}", line_of(marker))
}

fn run_mode(mode: &str, commands: &[&str]) -> String {
    let target = build_example("signal_target", "signal_target.c", &["-pthread"]);
    let mut script = commands.to_vec();
    script.push("quit");
    run_script(&target, &[mode], &script)
}

/// TC-EXEC-36: シグナルで停止した後に `continue` すると、対象のハンドラが
/// 呼ばれる。
#[test]
fn continue_delivers_the_signal_to_its_handler() {
    let out = run_mode("handler", &["run", "continue", "continue", "continue"]);
    assert_count(&out, STOPPED_BY_USR1, 2);
    assert_contains(&out, "プロセスは終了しました (code=2)");
}

/// TC-EXEC-37 (異常系): ハンドラの無いシグナルや不正なメモリアクセスは、報告後の
/// 再開で対象を終了させる。その後も再実行できる。
#[test]
fn unhandled_signals_terminate_the_target_after_being_reported() {
    let out = run_mode(
        "default",
        &["run", "continue", "continue", "info threads", "run"],
    );
    assert_count(&out, STOPPED_BY_USR1, 1);
    assert_count(&out, "プロセスはシグナル SIGUSR1 で終了しました", 1);
    assert_count(&out, "プロセスを起動しました", 2);

    let breakpoint = break_at("/* crash here */");
    for command in ["continue", "step", "next", "stepi", "nexti"] {
        // クラッシュする命令そのものにブレークポイントがあっても報告する。
        let out = run_mode("crash", &[&breakpoint, "run", "continue", command, command]);
        assert_count(&out, "ブレークポイントで停止:", 1);
        assert_count(&out, "シグナル SIGSEGV を受信して停止しました", 1);
        assert_count(&out, "プロセスはシグナル SIGSEGV で終了しました", 1);
        assert_not_contains(&out, "予期しない wait 状態");
    }
}

/// TC-EXEC-38: `step`/`next`/`nexti` の途中で受けたシグナルも、`continue` と
/// 同じように報告する。続けて `step`/`next` するとハンドラの中で停止する。
#[test]
fn signals_during_stepping_are_reported_and_then_enter_the_handler() {
    let breakpoint = break_at("/* first raise */");
    for command in ["step", "next"] {
        let out = run_mode(
            "handler",
            &[
                &breakpoint,
                "run",
                "continue",
                command,
                command,
                "backtrace",
                "continue",
                "continue",
            ],
        );
        assert_count(&out, STOPPED_BY_USR1, 2);
        assert_contains(
            &out,
            &format!("signal_target.c:{}\n", line_of("void on_signal")),
        );
        assert_contains(&out, "in on_signal");
        assert_contains(&out, "プロセスは終了しました (code=2)");
        assert_not_contains(&out, "予期しない wait 状態");
        assert_not_contains(&out, "停止 (SIGTRAP)");
    }
}

/// TC-EXEC-39: ハンドラのブレークポイントでもシグナル1回につき1回だけ停止する。
#[test]
fn breakpoints_in_handlers_are_hit_once_per_signal() {
    let handler = break_at("/* line in handler */");
    let mut commands = vec![handler.as_str(), "run"];
    commands.extend(["continue"; 5]);
    let out = run_mode("handler", &commands);
    assert_count(&out, STOPPED_BY_USR1, 2);
    assert_count(&out, "ブレークポイントで停止:", 2);
    assert_contains(&out, "プロセスは終了しました (code=2)");
}

/// TC-EXEC-40: デバッガの操作に使う `SIGINT` と、ハンドラの無い `SIGTSTP` は
/// 報告だけを行い、対象には渡さない。ハンドラのある `SIGTSTP` は渡す。
#[test]
fn interrupt_and_stop_signals_are_not_passed_without_a_handler() {
    let resume = ["run", "continue", "continue", "continue"];
    for (mode, signal, code) in [
        ("int", "SIGINT", 0),
        ("tstp", "SIGTSTP", 0),
        ("tstp-handler", "SIGTSTP", 2),
    ] {
        let out = run_mode(mode, &resume);
        assert_count(
            &out,
            &format!("シグナル {signal} を受信して停止しました"),
            2,
        );
        assert_contains(&out, &format!("プロセスは終了しました (code={code})"));
    }
}

/// TC-EXEC-41: それぞれのスレッドが受けたシグナルは、そのスレッドに届く。
#[test]
fn signals_are_delivered_to_the_thread_that_received_them() {
    let out = run_mode("threads", &["run", "continue", "continue", "continue"]);
    assert_count(&out, STOPPED_BY_USR1, 1);
    assert_count(&out, "シグナル SIGUSR2 を受信して停止しました", 1);
    assert_contains(&out, "プロセスは終了しました (code=2)");
}

/// TC-EXEC-42: リアルタイムシグナルは停止を報告せずに渡す。これを使う
/// `pthread_cancel` も、`continue` と `next` のどちらでも働く。
#[test]
fn realtime_signals_are_passed_without_stopping() {
    let out = run_mode("realtime", &["run", "continue"]);
    assert_contains(&out, "プロセスは終了しました (code=2)");
    assert_not_contains(&out, "エラー:");

    let out = run_mode("cancel", &["run", "continue"]);
    assert_contains(&out, "プロセスは終了しました (code=7)");
    assert_not_contains(&out, "エラー:");

    let breakpoint = break_at("/* line of cancel */");
    let out = run_mode(
        "cancel",
        &[&breakpoint, "run", "continue", "next", "next", "continue"],
    );
    assert_contains(
        &out,
        &format!("signal_target.c:{}\n", line_of("/* line of join */") + 1),
    );
    assert_contains(&out, "プロセスは終了しました (code=7)");
    assert_not_contains(&out, "エラー:");
}

/// TC-EXEC-43: `signal 0` はシグナルを渡さずに再開する。クラッシュの原因を
/// 直せば続行でき、直さなければ同じ命令でまた停止する。
#[test]
fn signal_zero_resumes_without_delivering() {
    let segv = "シグナル SIGSEGV を受信して停止しました";
    let out = run_mode(
        "null",
        &[
            "run",
            "continue",
            "signal 0",
            "set $rax = fixed",
            "signal 0",
        ],
    );
    assert_count(&out, segv, 2);
    assert_contains(&out, "プロセスは終了しました (code=7)");

    let out = run_mode("handler", &["run", "continue", "signal 0", "signal 0"]);
    assert_count(&out, STOPPED_BY_USR1, 2);
    assert_contains(&out, "プロセスは終了しました (code=0)");
}

/// TC-EXEC-44: `signal <シグナル>` は、停止の原因と違うシグナルや、`handle` で
/// 渡さない設定にしたシグナルも渡す。
#[test]
fn signal_command_delivers_the_given_signal() {
    let out = run_mode(
        "handler",
        &[
            "handle SIGUSR1 nopass",
            "run",
            "continue",
            "signal SIGUSR1",
            "continue",
        ],
    );
    assert_count(&out, STOPPED_BY_USR1, 2);
    assert_contains(&out, "プロセスは終了しました (code=1)");

    let out = run_mode("handler", &["run", "continue", "signal term"]);
    assert_contains(&out, "プロセスはシグナル SIGTERM で終了しました");
}

/// TC-EXEC-45: `handle` で、停止・表示・受け渡しをシグナルごとに変えられる。
/// 停止した後の変更も、次の再開に反映される。
#[test]
fn handle_controls_stop_print_and_pass() {
    let received = "シグナル SIGUSR1 を受信しました";
    for (actions, prints, code) in [
        ("nostop", 2, 2),
        ("nostop noprint", 0, 2),
        ("noprint nopass", 0, 0),
    ] {
        let handle = format!("handle SIGUSR1 {actions}");
        let out = run_mode("handler", &[&handle, "run", "continue"]);
        assert_not_contains(&out, STOPPED_BY_USR1);
        assert_count(&out, received, prints);
        assert_contains(&out, &format!("プロセスは終了しました (code={code})"));
    }

    let out = run_mode(
        "handler",
        &[
            "run",
            "continue",
            "handle usr1 nopass",
            "continue",
            "handle 10 pass nostop",
            "continue",
            "info signals SIGUSR1",
            "run",
            "continue",
        ],
    );
    assert_count(&out, STOPPED_BY_USR1, 2);
    assert_contains(&out, "プロセスは終了しました (code=1)");
    // 設定は `run` し直しても残る。
    assert_count(
        &out,
        "SIGUSR1   停止: いいえ, 表示: はい, 対象に渡す: はい",
        2,
    );
    assert_contains(&out, "プロセスは終了しました (code=2)");
}

/// TC-EXEC-46: `nostop` のシグナルを頻繁に受けても、`step`/`next`/`continue` は
/// ハンドラの中や同じ場所で余計に止まらず、1回に1行ずつ進む。
#[test]
fn nostop_signals_do_not_disturb_stepping() {
    let marker = line_of("/* line in loop */");
    let breakpoint = break_at("/* line in loop */");
    for command in ["step", "next"] {
        let mut commands = vec![
            "handle SIGALRM nostop noprint",
            &breakpoint,
            "run",
            "continue",
        ];
        // ループの2行を交互に進むので、偶数回なら同じ行に戻る。
        commands.extend([command; 100]);
        commands.extend(["continue"; 50]);
        commands.extend(["print i", "delete 1", "continue"]);
        let out = run_mode("timer", &commands);
        assert_count(&out, &format!("signal_target.c:{marker}\n"), 101);
        assert_count(&out, &format!("signal_target.c:{}\n", marker - 1), 50);
        assert_contains(&out, "\ni = 100\n");
        assert_not_contains(&out, "<on_signal>");
        assert_not_contains(
            &out,
            &format!("signal_target.c:{}\n", line_of("void on_signal")),
        );
        assert_contains(&out, "プロセスは終了しました (code=9)");
    }

    // ハンドラの中のブレークポイントでは停止する。
    let handler = break_at("/* line in handler */");
    let mut commands = vec![
        "handle SIGALRM nostop noprint",
        &handler,
        &breakpoint,
        "run",
    ];
    commands.extend(["continue"; 2]);
    commands.extend(["step"; 600]);
    let out = run_mode("timer", &commands);
    assert_contains(&out, "<on_signal>");
    assert_not_contains(&out, "停止 (SIGTRAP)");
    assert_not_contains(&out, "エラー");
}

/// TC-EXEC-47: 待っている相手のスレッドが `nostop` のシグナルを受けても、`next`
/// は中断しない。
#[test]
fn nostop_signals_in_other_threads_do_not_interrupt_next() {
    let breakpoint = break_at("/* line of join in threads */");
    let out = run_mode(
        "threads",
        &[
            "handle SIGUSR1 nostop",
            "handle SIGUSR2 nostop noprint",
            &breakpoint,
            "run",
            "continue",
            "next",
            "next",
            "delete 1",
            "continue",
        ],
    );
    assert_count(&out, "シグナル SIGUSR1 を受信しました", 1);
    assert_not_contains(&out, "を受信して停止しました");
    assert_contains(&out, "プロセスは終了しました (code=2)");
}

/// TC-EXEC-48 (異常系): 不正な指定はエラーか使い方の表示になり、設定は変わらない。
#[test]
fn invalid_signal_arguments_are_rejected_without_changes() {
    let out = run_mode(
        "handler",
        &[
            "handle",
            "handle SIGUSR1",
            "signal",
            "signal 0 1",
            "handle FOO stop",
            "handle SIGUSR1 nostop bogus",
            "handle 0 stop",
            "handle 99 stop",
            "handle SIGINT nostop",
            "handle SIGTRAP pass",
            "handle SIGKILL nostop",
            "handle SIGSTOP pass",
            "signal BAR",
            "signal 0",
            "info signals BAZ",
            "info signals",
        ],
    );
    assert_count(&out, "使い方: handle ", 2);
    assert_count(&out, "使い方: signal ", 2);
    assert_count(&out, "エラー: 不明なシグナル:", 5);
    assert_count(&out, "エラー: 不明な動作: 'bogus'", 1);
    assert_count(&out, "の動作は変更できません", 3);
    assert_count(&out, "エラー: SIGINT は", 1);
    assert_count(&out, "エラー: プロセスは実行されていません", 1);
    assert_contains(&out, "SIGUSR1   停止: はい, 表示: はい, 対象に渡す: はい");
    assert_contains(&out, "SIGINT    停止: はい, 表示: はい, 対象に渡す: いいえ");
}
