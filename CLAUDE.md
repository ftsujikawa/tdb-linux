# CLAUDE.md

このファイルは、このリポジトリで作業する Claude Code (claude.ai/code) 向けのガイドです。

## 概要

`tdb` は Rust 2021 + `ptrace(2)` で実装した、Linux/x86_64 向け C プログラム用の対話型デバッガです（GDB 風の `(tdb)` プロンプト）。ELF シンボルと DWARF を使い、ブレークポイント（条件付き含む）、ハードウェアウォッチポイント、`step`/`next`、変数・構造体・配列の `print`/`set`、マルチスレッド/`fork` 追跡、メモリリーク追跡、日本語/英語表示に対応します。コマンド仕様は `README.md`、設計・要件・テストは `docs/` が正です。

## よく使うコマンド

```sh
cargo build                     # 開発ビルド（build.rs が式パーサー/コマンドレキサーを生成）
cargo build --release           # target/release/tdb
cargo run -- examples/hello     # 起動（対象への引数はパスの後ろ）
gcc -g -O0 -o examples/hello examples/hello.c   # 手動確認用サンプル

cargo fmt --check
env -u LC_ALL cargo test --locked -- --test-threads=1   # CI と同じ実行方法
cargo test --test bp_tests                              # テストファイル単位
cargo test --test location_tests error_cases            # 名前で絞り込み
cargo llvm-cov --all-targets                            # カバレッジ（cargo-llvm-cov は別途 install）
```

- CI（`.github/workflows/test.yml`）は Rust 1.100.0、`ubuntu-24.04`、`push` 時に上記のテストコマンドを実行します。
- テストには GCC と `ptrace` の許可が必要です。`location_tests` は `nm` と `readelf`、`leak_tests` は `nm` と静的リンク用の `libc.a` も使います。
- `expr.y` の `UMINUS` 未使用トークン警告は既知の警告です（`build.rs` 参照）。

## アーキテクチャ

処理の流れ: `main.rs`（ロケール判定・`Debugger::new`・SIGINT 転送）→ `repl.rs::run_repl`/`dispatch`（コマンド解釈）→ `Debugger` のメソッド。

- `src/debugger.rs`: `Debugger` 構造体の状態と初期化のみ。`impl Debugger` は責務ごとに `src/debugger/` へ分割されています。
  - `process.rs`（起動・待機・スレッド/fork 管理・kill）、`execution.rs`（continue/step/next/stepi/nexti/up）、`breakpoints.rs`（ブレークポイント・ウォッチポイント）、`inspection.rs`（変数/メモリ/レジスタ/ソース/スタック表示と代入）、`locations.rs`（DWARF 場所式評価・CFI による CFA 解決）、`leak_tracking.rs`（malloc/free フック）、`signals.rs`（シグナルの報告と受け渡し。対象の再開は `resume`、待機は `wait_status` を使う）。
- `dwarf_info.rs`（gimli で行番号・関数・変数・型・CFI を解析）、`elf_info.rs`（goblin で `STT_FUNC` シンボル）、`disasm.rs`（iced-x86）、`registers.rs`（ptrace レジスタ入出力、x87/SSE 変換）、`breakpoint.rs`（`int3` パッチ）、`leak.rs`（リーク追跡の状態）。
- 式評価: `src/expr.l` + `src/expr.y`（grmtools）→ 構文木 `RawExpr` → `expr.rs::eval_ast` で評価します。パーサーのアクションでは評価しません。エラー回復は `RecoveryKind::None` で無効にしているため、構文エラーは修復せずにそのまま報告します（`build.rs` のコメント参照）。
- コマンド行の分割は `src/command.l`（文法なしのレキサー）で行い、各コマンドの引数は `repl.rs` の Rust コードで解釈します。構文を変えるときは `.l`/`.y` を編集してください。生成コードは `target/` 内にあり、コミットしません。

## 実装上の約束事

- **エラー処理**: `Debugger` の API は `anyhow::Result` を返します。`repl.rs::dispatch` がエラーを表示して REPL を続行するので、1つのコマンドの失敗でセッションを終了させないでください。異常系でパニックさせないことがテストの合格条件です。ベストエフォートで許容する ptrace 失敗（フォーカス外のスレッドへの `PTRACE_POKEUSER` など）は、`let _ = ...` で明示的に無視します。
- **i18n**: ユーザー向けメッセージはすべて `t!("キー", 名前 = 値)` で出力し、`locales/app.yml`（`_version: 2`）の `ja` と `en` の両方を更新してください。関数名・変数名・レジスタ名や `on`/`off` などの構文は翻訳しません。コマンドを追加・変更した場合は `help` の訳文も更新してください。
- **スレッドモデル**: all-stop ではありません。フォーカス中のスレッド（`current_tid`）だけが停止し、それ以外は動き続けます。ウォッチポイント（DR0–DR7）はスレッドごとの状態なので、全スレッドと新しく検出したスレッド/プロセスに反映します。`int3` はプロセスごとのメモリパッチです。
- **既知の前提**: `backtrace`/`up` は `rbp` チェインが前提です。ウォッチポイントは書き込み監視のみで最大4個です。ASLR は無効にし、PIE のバイアスは `AT_ENTRY` から求めます。既知の制限は `README.md` と `docs/テスト仕様書.md` の10章にまとまっています。制限を解消した場合は文書も更新してください。

## テストの書き方

- 統合テストは `tests/*_tests.rs`（カテゴリ別: bp/wp/exec/signal/thread/view/expr/leak/i18n_misc/location/elf）にあります。`#[path = "support/mod.rs"] mod support;` でヘルパーを読み込み、`build_example(...)`/`target_hello()` などで `examples/*.c` を `target/test-fixtures/` にビルドします。そのうえで `run_script(&target, &args, &[コマンド...])` や `Session`（`send`/`wait_for`/`sync`/`interrupt`/`finish`）で tdb を子プロセスとして操作し、出力を検証します。
- `Session` は `LC_ALL` を引き継がず、既定では日本語で起動します。そのため、多くのテストは日本語メッセージで `assert_contains` しています。メッセージを変更すると既存テストが壊れることがあります。
- テスト名には検証する動作が分かる名前を付けてください（例: `duplicate_breakpoint_at_same_address_is_rejected`）。仕様書に対応するテストには `/// TC-BP-01: ...` のようにテストケース ID を書きます。要件（`docs/要件定義書.md` の REQ-ID）とテストケース（`docs/テスト仕様書.md` の TC-ID）は対応付けられているので、機能を追加したら両方の文書を更新してください。
- コマンドを変更したら、正常系と関連するエラー系の両方をテストしてください。アドレスや pid など環境に依存する値を完全一致で検証しないでください。

## 注意点

- `examples/` でビルドしたバイナリは git 管理外です（`.gitignore` 参照）。テストは `target/test-fixtures/` に別途ビルドするので、`examples/` のバイナリは使いません。
- CLI の動作を変えたら `README.md` のコマンド一覧と説明も更新してください。
- コミットの件名は日本語で、変更したコマンドや動作を具体的に書きます（例: 「条件付きブレークポイントとDWARF変数評価を拡張」）。1コミットにつき目的は1つにしてください。
