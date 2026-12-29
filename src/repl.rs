use crate::debugger::Debugger;
use crate::expr;
use lrlex::lrlex_mod;
use lrpar::{Lexeme, Lexer, NonStreamingLexer};
use rust_i18n::t;
use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;

lrlex_mod!("command.l");

/// コマンド行を空白区切りの単語列に分割する。`split_whitespace()` と
/// 等価な結果を返すが、実装は `lrlex` (grmtools) で生成したレキサー
/// (`command.l`)。各コマンドの引数解釈自体は従来通り `dispatch` 以下の
/// Rust コードが行う(字句分割の実装だけを置き換える)。
fn tokenize_command(line: &str) -> Vec<&str> {
    let lexerdef = command_l::lexerdef();
    let lexer = lexerdef.lexer(line);
    lexer
        .iter()
        .filter_map(Result::ok)
        .map(|lexeme| lexer.span_str(lexeme.span()))
        .collect()
}

pub fn run_repl(mut dbg: Debugger) {
    let mut rl = DefaultEditor::new().expect("failed to init line editor");
    println!("{}", t!("repl.banner", path = dbg.program_path().display()));
    println!("{}", t!("repl.banner_hint"));

    loop {
        let readline = rl.readline("(tdb) ");
        match readline {
            Ok(line) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let _ = rl.add_history_entry(line);
                if !dispatch(&mut dbg, line) {
                    break;
                }
            }
            Err(ReadlineError::Interrupted) => {
                println!("{}", t!("repl.ctrl_c_hint"));
                continue;
            }
            Err(ReadlineError::Eof) => break,
            Err(e) => {
                eprintln!("{}", t!("repl.input_error", err = e));
                break;
            }
        }
    }
}

/// false を返したらループを終了する。
fn dispatch(dbg: &mut Debugger, line: &str) -> bool {
    let tokens = tokenize_command(line);
    let mut parts = tokens.iter().copied();
    let cmd = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();

    dbg.detect_termination();
    let result = match cmd {
        "run" | "r" => dbg.start(),
        "break" | "b" => match rest.first() {
            Some(spec) => {
                if rest.len() == 1 {
                    dbg.break_at_spec(spec)
                } else if rest.get(1) == Some(&"if") && rest.len() > 2 {
                    dbg.break_at_spec_with_condition(spec, Some(&rest[2..].join(" ")))
                } else {
                    Err(anyhow::anyhow!("{}", t!("repl.usage_break")))
                }
            }
            None => {
                println!("{}", t!("repl.usage_break"));
                Ok(())
            }
        },
        "info" | "i" => match rest.first().copied() {
            Some("breakpoints") | Some("b") => {
                dbg.list_breakpoints();
                Ok(())
            }
            Some("watchpoints") | Some("w") => {
                dbg.list_watchpoints();
                Ok(())
            }
            Some("threads") | Some("t") => dbg.list_threads(),
            Some("registers") | Some("r") => dbg.print_regs(),
            Some("signals") | Some("s") => dbg.list_signal_policies(rest.get(1).copied()),
            _ => {
                println!("{}", t!("repl.usage_info"));
                Ok(())
            }
        },
        "thread"
            if rest.first().copied() == Some("apply") && rest.get(1).copied() == Some("all") =>
        {
            if rest.len() <= 2 {
                println!("{}", t!("repl.usage_thread_apply_all"));
                Ok(())
            } else {
                let sub_cmd = rest[2..].join(" ");
                if !thread_apply_all(dbg, &sub_cmd) {
                    return false;
                }
                Ok(())
            }
        }
        "thread" => match rest.first().and_then(|s| s.parse::<u32>().ok()) {
            Some(id) => dbg.switch_thread(id),
            None => {
                println!("{}", t!("repl.usage_thread"));
                Ok(())
            }
        },
        "lock" => match rest.first().and_then(|s| s.parse::<u32>().ok()) {
            Some(id) => dbg.lock_thread(id),
            None => {
                println!("{}", t!("repl.usage_lock"));
                Ok(())
            }
        },
        "unlock" => dbg.unlock_thread(),
        "watch" => handle_watch(dbg, &rest),
        "delete" | "d" => match rest.first().and_then(|s| s.parse::<u32>().ok()) {
            Some(id) => dbg.delete_breakpoint(id),
            None => {
                println!("{}", t!("repl.usage_delete"));
                Ok(())
            }
        },
        "continue" | "c" => dbg.cont(),
        "signal" => match rest.as_slice() {
            [signal] => dbg.cont_with_signal(signal),
            _ => {
                println!("{}", t!("repl.usage_signal"));
                Ok(())
            }
        },
        "handle" => match rest.as_slice() {
            [signal, actions @ ..] if !actions.is_empty() => dbg.set_signal_policy(signal, actions),
            _ => {
                println!("{}", t!("repl.usage_handle"));
                Ok(())
            }
        },
        "stepi" | "si" => dbg.stepi(),
        "nexti" | "ni" => dbg.nexti(),
        "step" | "s" => dbg.step_line(),
        "next" | "n" => dbg.next_line(),
        "up" => dbg.up(),
        "backtrace" | "bt" => dbg.backtrace(),
        "syms" => {
            dbg.list_symbols(rest.first().copied());
            Ok(())
        }
        "lines" => {
            dbg.list_lines(rest.first().copied());
            Ok(())
        }
        "list" | "l" => dbg.list_source(rest.first().copied()),
        "leak" => match rest.first().copied() {
            Some("on") => {
                dbg.set_leak_tracking(true);
                Ok(())
            }
            Some("off") => {
                dbg.set_leak_tracking(false);
                Ok(())
            }
            None => {
                dbg.show_leak_status();
                Ok(())
            }
            Some(other) => {
                println!("{}", t!("repl.leak_unknown_arg", arg = other));
                Ok(())
            }
        },
        "leaks" => {
            dbg.list_leaks();
            Ok(())
        }
        "print" | "p" => handle_print(dbg, None, &rest),
        other if other.starts_with("print/") => {
            handle_print(dbg, Some(&other["print/".len()..]), &rest)
        }
        other if other.starts_with("p/") => handle_print(dbg, Some(&other["p/".len()..]), &rest),
        "show" => match rest.first().copied() {
            Some("print") => {
                println!(
                    "print pretty: {}",
                    if dbg.print_pretty() { "on" } else { "off" }
                );
                match dbg.print_elements() {
                    Some(n) => println!("print elements: {}", n),
                    None => println!("print elements: unlimited"),
                }
                Ok(())
            }
            Some("locals") => dbg.list_locals(),
            Some("args") => dbg.list_args(),
            Some("globals") => dbg.list_globals(),
            _ => {
                println!("{}", t!("repl.usage_show"));
                Ok(())
            }
        },
        "set" => match rest.first().copied() {
            Some("print") => handle_set_print(dbg, &rest[1..]),
            Some(assign) => handle_set(dbg, assign, &rest[1..]),
            None => {
                println!("{}", t!("repl.usage_set"));
                Ok(())
            }
        },
        "kill" | "k" => dbg.kill(),
        "help" | "h" | "?" => {
            print!("{}", t!("help"));
            Ok(())
        }
        "lang" => {
            match rest.first().copied() {
                Some(l @ ("en" | "ja")) => {
                    rust_i18n::set_locale(l);
                    println!("{}", t!("repl.lang_switched", lang = l));
                }
                Some(other) => {
                    println!("{}", t!("repl.lang_unknown", arg = other));
                }
                None => {
                    println!("{}", t!("repl.lang_current", lang = &*rust_i18n::locale()));
                }
            }
            Ok(())
        }
        "quit" | "q" | "exit" => {
            if dbg.is_running() {
                let _ = dbg.kill();
            }
            return false;
        }
        other if other == "x" || other.starts_with("x/") => handle_examine(dbg, other, &rest),
        other => {
            println!("{}", t!("repl.unknown_command", cmd = other));
            Ok(())
        }
    };

    if let Err(e) = result {
        println!("{}", t!("repl.error_prefix", err = format!("{:#}", e)));
    }
    true
}

/// `thread apply all <command>` を実装する。既知の全スレッド(`fork(2)`
/// 由来の別プロセスのスレッドも含む、`info threads` に出てくる全番号)へ
/// 番号順にフォーカスを切り替えながら `sub_cmd` を実行し、最後に元の
/// フォーカスへ戻す。対象スレッドが停止していない等でフォーカスできなければ
/// そのスレッドはスキップして次へ進む。`sub_cmd` が `quit` 等で REPL
/// ループの終了を要求した場合、フォーカスは復元せずに `false` を返す
/// (`quit` は既に `dbg.kill()` 側でセッション状態をクリア済みのため)。
fn thread_apply_all(dbg: &mut Debugger, sub_cmd: &str) -> bool {
    let ids = dbg.thread_ids_sorted();
    let saved = dbg.current_focus();
    for id in ids {
        match dbg.focus_thread_for_apply(id) {
            Ok(()) => {
                println!("{}", t!("repl.thread_apply_header", id = id));
                if !dispatch(dbg, sub_cmd) {
                    return false;
                }
            }
            Err(e) => println!(
                "{}",
                t!("repl.thread_apply_skip", id = id, err = format!("{:#}", e))
            ),
        }
    }
    dbg.restore_focus(saved);
    true
}

/// `print`/`p` を実行する。`fmt` は `print/x` のようにコマンド名にくっついた
/// フォーマット指定(無ければ `rest` の先頭が `/x` のような形なのでそちらを
/// 見る)。フォーマット未指定時は従来通り(ポインタなら16進+10進、既知の
/// 非ポインタ型なら10進のみ、型不明なら16進+10進)。
fn handle_print(dbg: &mut Debugger, fmt: Option<&str>, rest: &[&str]) -> anyhow::Result<()> {
    let (fmt, expr_toks): (Option<char>, &[&str]) = match fmt {
        Some(f) => (f.chars().next(), rest),
        None => match rest.first().and_then(|t| t.strip_prefix('/')) {
            Some(f) => (f.chars().next(), &rest[1..]),
            None => (None, rest),
        },
    };

    if expr_toks.is_empty() {
        println!("{}", t!("repl.usage_print"));
        return Ok(());
    }
    let text = expr_toks.join(" ");
    let result = expr::eval_typed(&text, dbg)?;

    match fmt {
        None => match result {
            expr::PrintResult::Text(s) => println!("{} = {}", text, s),
            expr::PrintResult::Value(expr::Value::Float(f), hint) => match hint {
                Some(h) if dbg.print_pretty() => println!("{} = ({}){}", text, h.type_name, f),
                _ => println!("{} = {}", text, f),
            },
            expr::PrintResult::Value(expr::Value::UInt(u), hint) => match hint {
                Some(h) if dbg.print_pretty() => println!("{} = ({}){}", text, h.type_name, u),
                Some(_) => println!("{} = {}", text, u),
                None => println!("{} = {:#018x} ({})", text, u, u),
            },
            expr::PrintResult::Value(expr::Value::Int(i), hint) => match hint {
                Some(h) if dbg.print_pretty() && h.is_pointer => {
                    println!("{} = ({}){:#x}", text, h.type_name, i as u64)
                }
                Some(h) if dbg.print_pretty() => println!("{} = ({}){}", text, h.type_name, i),
                Some(h) if h.is_pointer => println!("{} = {:#018x} ({})", text, i as u64, i),
                Some(_) => println!("{} = {}", text, i),
                None => println!("{} = {:#018x} ({})", text, i as u64, i),
            },
        },
        Some(f) => {
            let value = match result {
                expr::PrintResult::Text(_) => {
                    anyhow::bail!("{}", t!("repl.fmt_struct_unsupported", f = f))
                }
                expr::PrintResult::Value(v, _) => v,
            };
            let i = value.as_i64();
            match f {
                'x' => println!("{} = {:#x}", text, i as u64),
                'o' => {
                    let u = i as u64;
                    println!(
                        "{} = {}",
                        text,
                        if u == 0 {
                            "0".to_string()
                        } else {
                            format!("0{:o}", u)
                        }
                    );
                }
                't' => println!("{} = {:b}", text, i as u64),
                'd' | 'i' => println!("{} = {}", text, i),
                'c' => {
                    let b = (i as u64 & 0xff) as u8;
                    println!("{} = {} {}", text, i, format_char(b));
                }
                's' => {
                    let s = read_c_string(dbg, i as u64)?;
                    println!("{} = \"{}\"", text, s);
                }
                other => anyhow::bail!("{}", t!("repl.fmt_unknown", other = other)),
            }
        }
    }
    Ok(())
}

fn format_char(b: u8) -> String {
    if (0x20..=0x7e).contains(&b) {
        format!("'{}'", b as char)
    } else {
        format!("'\\x{:02x}'", b)
    }
}

/// addr からヌル終端文字列を読み取る。読み取る最大バイト数は
/// `set print elements` (既定 200、`unlimited` なら無制限) に従う。
fn read_c_string(dbg: &Debugger, addr: u64) -> anyhow::Result<String> {
    let max_len = dbg.print_elements().unwrap_or(usize::MAX);
    let mut bytes = Vec::new();
    let mut cur = addr;
    while bytes.len() < max_len {
        let chunk = dbg.read_mem(cur, 8)?;
        for &b in &chunk {
            if b == 0 {
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.push(b);
            if bytes.len() >= max_len {
                break;
            }
        }
        cur += 8;
    }
    Ok(format!("{}...", String::from_utf8_lossy(&bytes)))
}

/// GDB の `set print ...` 系サブコマンド。このツールでは代表として
/// `pretty`(構造体の複数行表示)と `elements`(文字列/構造体表示の要素数
/// 上限)のみをサポートする(GDB 本家にある他の `set print` オプション
/// (`address`, `null-stop` 等)は未対応)。
fn handle_set_print(dbg: &mut Debugger, rest: &[&str]) -> anyhow::Result<()> {
    match rest {
        ["pretty", "on"] => {
            dbg.set_print_pretty(true);
            Ok(())
        }
        ["pretty", "off"] => {
            dbg.set_print_pretty(false);
            Ok(())
        }
        ["elements", "unlimited"] => {
            dbg.set_print_elements(None);
            Ok(())
        }
        ["elements", n] => {
            let n: usize = n
                .parse()
                .map_err(|_| anyhow::anyhow!("{}", t!("repl.usage_set_print_elements")))?;
            dbg.set_print_elements(Some(n));
            Ok(())
        }
        _ => {
            println!("{}", t!("repl.usage_set_print"));
            Ok(())
        }
    }
}

fn handle_set(dbg: &mut Debugger, first_tok: &str, rest_toks: &[&str]) -> anyhow::Result<()> {
    // "set $reg=式" / "set *<addr式>=式" または " = " と区切られた形式のどちらにも対応する。
    let full = if rest_toks.is_empty() {
        first_tok.to_string()
    } else {
        format!("{} {}", first_tok, rest_toks.join(" "))
    };
    let (target, val_expr) = full
        .split_once('=')
        .ok_or_else(|| anyhow::anyhow!("{}", t!("repl.usage_set_full")))?;
    let target = target.trim();
    let value = expr::eval(val_expr.trim(), dbg)?;

    if let Some(addr_expr) = target.strip_prefix('*') {
        let addr = expr::eval(addr_expr.trim(), dbg)?.as_i64() as u64;
        // メモリ書き換えは従来通り1バイト単位 (コードパッチ用途を想定)。
        return dbg.write_mem(addr, &[value.as_i64() as u8]);
    }

    if let Some(reg_name) = target.strip_prefix('$') {
        return dbg.set_reg(reg_name, value);
    }

    if let Some((base, steps)) = expr::parse_pure_chain(target, dbg)? {
        if !steps.is_empty() {
            return dbg.write_member_chain(&base, &steps, value);
        }
    }

    dbg.write_variable(target, value)
}

/// `watch <変数名>` は変数のアドレス・型サイズを DWARF 情報から解決し、
/// `watch *<addr式> [長さ]` は式を評価してアドレスを求める(長さ省略時は
/// 8バイト)。どちらもハードウェアウォッチポイント(書き込み監視、
/// 1/2/4/8バイトのいずれか)として設置する。
fn handle_watch(dbg: &mut Debugger, rest: &[&str]) -> anyhow::Result<()> {
    let target = rest
        .first()
        .ok_or_else(|| anyhow::anyhow!("{}", t!("repl.usage_watch")))?;
    if let Some(addr_expr) = target.strip_prefix('*') {
        let addr = expr::eval(addr_expr, dbg)?.as_i64() as u64;
        let len: u8 = match rest.get(1) {
            Some(s) => s
                .parse()
                .map_err(|_| anyhow::anyhow!("{}", t!("repl.watch_len_parse_failed", s = s)))?,
            None => 8,
        };
        return dbg.add_watchpoint(addr, len, format!("*{:#x}", addr));
    }
    dbg.watch_variable(target)
}

/// `x/<n> <addr|$reg>` または `x /<n> <addr|$reg>` を実行する。`<n>` を省略した
/// 場合は16バイト。
fn handle_examine(dbg: &Debugger, cmd: &str, rest: &[&str]) -> anyhow::Result<()> {
    const DEFAULT_COUNT: u64 = 16;
    const LINE_LEN: u64 = 8;
    let attached = cmd.split_once('/').map(|(_, count)| count);
    let separate = rest.first().and_then(|word| word.strip_prefix('/'));
    let (count, operands) = match (attached, separate) {
        (Some(count), _) => (Some(count), rest),
        (None, Some(count)) => (Some(count), &rest[1..]),
        (None, None) => (None, rest),
    };
    let &[addr] = operands else {
        println!("{}", t!("repl.usage_examine_bytes"));
        return Ok(());
    };
    let count = match count {
        Some(text) => text
            .parse::<u64>()
            .ok()
            .filter(|&count| count > 0)
            .ok_or_else(|| anyhow::anyhow!("{}", t!("repl.examine_bad_count", s = text)))?,
        None => DEFAULT_COUNT,
    };
    let addr = match addr.strip_prefix('$') {
        Some(reg) => dbg.get_reg(reg)?,
        None => {
            let digits = addr
                .strip_prefix("0x")
                .or_else(|| addr.strip_prefix("0X"))
                .unwrap_or(addr);
            u64::from_str_radix(digits, 16)
                .map_err(|_| anyhow::anyhow!("{}", t!("repl.examine_bad_addr", s = addr)))?
        }
    };
    // バイト数が大きくても、読める所までは表示する。
    let mut offset = 0;
    while offset < count {
        let line_addr = addr.wrapping_add(offset);
        let bytes = dbg.read_mem(line_addr, LINE_LEN.min(count - offset) as usize)?;
        print!("{:#018x}:", line_addr);
        for b in bytes {
            print!(" {:02x}", b);
        }
        println!();
        offset += LINE_LEN;
    }
    Ok(())
}
