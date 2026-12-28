# CLAUDE.md

このファイルは、このリポジトリで作業する Claude Code (claude.ai/code) 向けのガイドです。

## 概要

`tdb` は、Rust と `ptrace(2)` で書かれた GDB 風のコマンドライン C デバッガ。対応環境は Linux/x86_64 のみ。コメント・ドキュメント・コミットメッセージ・UI の既定言語は日本語。

## コマンド

```sh
cargo build                                  # expr.y の「Unused token UMINUS」警告は既知で、無視してよい
cargo run -- examples/hello [引数...]         # 対象プログラムをデバッグする
cargo test                                   # 全テスト(結合テストのみ。単体テストは無い)
cargo test --test expr_tests                 # 1ファイル分のテスト
cargo test --test expr_tests set_register_value   # 1テストのみ
cargo clippy --all-targets                   # 既存の警告あり
```

コードは rustfmt で整形されていない。`cargo fmt` を実行するとソースの大半が書き換わる。

### テストが使うサンプルバイナリ

テストは `examples/*.c` を `gcc` でコンパイルしたバイナリをデバッグ対象にする。バイナリは git 管理外で、無いかソースより古い場合にテスト用ヘルパーが自動でビルドする。

DWARF にはビルド時の絶対パスが入るため、別の場所でビルドしたバイナリが残っていると、ソース行(`target.c:19` 等)を期待するテストが失敗する。その場合は `examples/` のバイナリを削除して再実行すれば、ビルドし直される。

## アーキテクチャ

`repl.rs` の `dispatch` が各コマンドを解釈し、`Debugger` (`debugger.rs`) のメソッドを呼ぶ。セッションの全状態とロジックのほぼすべては `Debugger` にある。他のモジュールは補助的な役割で、`elf_info.rs`(シンボル)、`dwarf_info.rs`(行番号・変数・型)、`registers.rs`、`disasm.rs`、`breakpoint.rs`(int3 の書き込み)、`leak.rs`(リーク追跡の状態のみ。フックは `debugger.rs` 側)がある。

### アドレス

ELF/DWARF のデータはリンク時アドレス、`breakpoints`・レジスタ・メモリは実行時アドレスを使う。変換には `load_bias` (`runtime_addr()`) を使う。PIE では `load_bias` が0以外になる。`run` 前に関数名で指定されたブレークポイントは `pending_breaks` で解決を待つ。

### 2系統の待機処理

- `cont`/`stepi` は `wait_and_report` を通る。全スレッドを対象に待機し (`waitpid(None, __WALL)`)、新規スレッドと fork された子プロセスの登録、`lock` の反映、停止したスレッドへのフォーカス切り替えを行う。
- `step`/`next` は `single_step_raw` + `classify_wait` を使う。フォーカス中のスレッドだけを待ち、新規スレッドは検出しない。

停止時の処理を変更する場合は、通常その両方に手を入れる必要がある。

### スレッドとプロセス

- `pid()` が返すのはプロセス ID ではなく、**フォーカス中のスレッド**の tid (`current_tid`)。メインプロセスは `self.pid`。
- all-stop 方式ではなく、フォーカス外のスレッドは動き続ける。そのためフォーカス外への ptrace 呼び出しは失敗することがあり、その失敗は意図的に無視している。
- ブレークポイントはメモリの書き換えなので、`processes`(メインと fork された子プロセス)の要素ごとに設置する。ウォッチポイントはデバッグレジスタ(DR0-DR3、最大4つ)なので、`threads` の要素ごとに設置する。

### ブレークポイント

- int3 で停止したら `rip` を1つ戻し、再開前に元のバイトへ戻して1命令だけ実行する必要がある(`step_over_current_breakpoint`。他スレッド用は `release_held_thread`)。この1命令の実行でウォッチポイントが発火することもある。
- `breakpoints`(アドレスがキー)には、`nexti`/`up`/`next` やリーク追跡が内部で使う一時ブレークポイントも入る。ユーザーが設置したものは `bp_ids` にあるものだけ。ウォッチポイント (`wp_ids`) も同じ通し番号を使う。
- `skip_target` は、`nexti`/`up` が停止を待っているアドレスで、リーク追跡が勝手に実行を再開するのを防ぐ。

### 式 (`print`/`set`/`watch`/`x`)

`build.rs` が `expr.l`/`expr.y` から字句解析器と構文解析器を生成する (grmtools)。パーサーのアクションは構文木 `RawExpr` を組み立てるだけで、評価は `expr.rs` の `eval_ast` が `Debugger` を参照して行う。パーサーのエラー回復は意図的に無効にしている。回復時に挿入されるトークンは中身が空で、アクションがパニックするため。`command.l` はコマンド行を単語に分割するだけ。

### 変数の位置

`DW_OP_call_frame_cfa` は CFI を読まずに `rbp+16` で近似し、`backtrace`/`up` は rbp チェインを辿る。そのため、対象プログラムにはフレームポインタが必要 (`-O0`)。

## 規約

- ユーザー向けの文言は `t!("キー", ...)` を通し、`locales/app.yml` に `ja` と `en` の両方を定義する。識別子とコマンド構文は翻訳しない。`help` の本文も同じファイルにある。
- コマンドのエラーは `anyhow::Result` で返し、REPL が表示する。エラーが起きても REPL は継続させる。
- テストは `tests/support/mod.rs` の `Session`/`run_script` で実際のバイナリを動かす。既定で `LANG=ja_JP.UTF-8` なので、日本語の出力に対して検証する。前の出力を見て次のコマンドを決める場合は `Session::sync()` を使う。アドレス・pid・スレッドの順序の具体的な値は検証しない。
- 各テストファイルは `docs/テスト仕様書.md` の1つまたは複数の章に対応する(`TC-*` のテストケース。`docs/要件定義書.md` の `REQ-*` に紐づく)。
- 動作の詳細は `README.md`(設計の理由は「実装の要点」、制限は「既知の制限」)と `docs/`(設計は `基本設計書.md`、処理手順は `詳細処理手順書.md`)にある。不可解な動作をバグと判断する前に確認し、動作を変えたら更新すること。
