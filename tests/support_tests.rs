#[path = "support/mod.rs"]
mod support;

use support::strip_repl_prompts;

#[test]
fn repl_prompts_are_removed_from_each_line_including_repeated_prompts() {
    let output = "banner\n(tdb) $rip = 0x401000\n(tdb) (tdb) * 1: 123\n(tdb) ";
    assert_eq!(
        strip_repl_prompts(output),
        "banner\n$rip = 0x401000\n* 1: 123\n"
    );
}

#[test]
fn prompt_normalization_preserves_indentation_embedded_text_and_line_endings() {
    let output = "(tdb) 0x401000: 41 42\r\n  2: 456\n    puts(\"(tdb) \");\ntext = \"(tdb) \"";
    assert_eq!(
        strip_repl_prompts(output),
        "0x401000: 41 42\r\n  2: 456\n    puts(\"(tdb) \");\ntext = \"(tdb) \""
    );
}

#[test]
fn prompt_normalization_handles_empty_and_partial_output_snapshots() {
    assert_eq!(strip_repl_prompts(""), "");
    assert_eq!(strip_repl_prompts("(td"), "(td");
    assert_eq!(strip_repl_prompts("(tdb) partial"), "partial");
    assert_eq!(strip_repl_prompts("\n\n"), "\n\n");
}
