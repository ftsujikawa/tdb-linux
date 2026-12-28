//! DWARF location lists, expression evaluation, and non-memory variable storage.
#[path = "support/mod.rs"]
mod support;
use std::{
    path::{Path, PathBuf},
    process::Command,
};
use support::*;

fn symbol(target: &Path, name: &str) -> u64 {
    let output = Command::new("nm").arg(target).output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let line = text
        .lines()
        .find(|line| line.split_whitespace().last() == Some(name))
        .unwrap();
    u64::from_str_radix(line.split_whitespace().next().unwrap(), 16).unwrap()
}

fn expression_target() -> PathBuf {
    build_example_custom(
        "location_expr_target",
        "location_expr_target.S",
        &["-no-pie"],
    )
}

fn at_expression_start(commands: &[&str]) -> String {
    let target = expression_target();
    let bp = format!("break *{:#x}", symbol(&target, "location_expr_start"));
    let mut script = vec!["lang en", "run", &bp, "continue"];
    script.extend_from_slice(commands);
    script.push("quit");
    run_script(&target, &[], &script)
}

#[test]
fn optimized_dwarf4_and_dwarf5_locations_read_and_write_registers_and_cfa_stack() {
    for version in ["-gdwarf-4", "-gdwarf-5"] {
        for pie in [false, true] {
            let name = format!("location_{}_{}", version, pie);
            let target = build_example_custom(
                &name,
                "location_target.c",
                &[
                    "-g",
                    version,
                    "-O1",
                    "-fomit-frame-pointer",
                    if pie { "-fPIE" } else { "-fno-pie" },
                    if pie { "-pie" } else { "-no-pie" },
                ],
            );
            // Confirm this test exercises a real location list, not just Exprloc.
            let dump = Command::new("readelf")
                .arg("--debug-dump=loc")
                .arg(&target)
                .output()
                .unwrap();
            let dump = String::from_utf8(dump.stdout).unwrap();
            assert!(
                dump.contains(if version == "-gdwarf-4" {
                    ".debug_loc section"
                } else {
                    ".debug_loclists section"
                }),
                "{dump}"
            );
            // Resolve PIE addresses after `run` through the debugger's symbol list.
            let mut session = Session::spawn(&target, &[]);
            session.send(&["lang en", "run", "syms location_live"]);
            let out = session.sync();
            let address = out
                .lines()
                .find(|line| line.ends_with(" location_live"))
                .unwrap_or_else(|| panic!("missing location_live symbol\n{out}"))
                .split_whitespace()
                .next()
                .unwrap();
            let bp = format!("break *{address}");
            session.send(&[
                &bp,
                "continue",
                "print input",
                "print computed",
                "print scalar",
                "print stack_value",
                "print ptr[1]",
                "show args",
                "show locals",
                "set input = 9",
                "set computed = 30",
                "set scalar = 2.5",
                "set stack_value = 21",
                "set ptr[1] = 40",
                "print input",
                "print computed",
                "print scalar",
                "print stack_value",
                "print ptr[1]",
                "continue",
                "quit",
            ]);
            let out = session.finish();
            for expected in [
                "input = 5",
                "computed = 12",
                "scalar = 1.5",
                "stack_value = 15",
                "ptr[1] = 20",
                "input = 9",
                "computed = 30",
                "scalar = 2.5",
                "stack_value = 21",
                "ptr[1] = 40",
                "Process exited (code=0)",
            ] {
                assert_contains(&out, expected);
            }
            assert_not_contains(&out, "Error:");
        }
    }
}

#[test]
fn loclistx_selects_half_open_pc_ranges_and_default_location() {
    let out = at_expression_start(&[
        "print moving",
        "print gap",
        "print default_value",
        "stepi",
        "print moving",
        "print gap",
        "print default_value",
        "print in_register",
    ]);
    assert_contains(&out, "moving = 287454020");
    assert_contains(&out, "moving = 1432778632");
    assert_contains(&out, "gap = 287454020");
    assert_contains(&out, "Variable value is unavailable at this PC");
    assert_contains(&out, "default_value = 287454020");
    assert_contains(&out, "default_value = 9");
    assert_contains(&out, "in_register = 287454020");
}

#[test]
fn expression_arithmetic_dereference_indexed_addresses_and_constants_are_values() {
    let out = at_expression_start(&[
        "print computed",
        "print frame_value",
        "print memory_value",
        "print implicit",
        "print typed",
        "print indexed",
        "print constant",
    ]);
    for expected in [
        "computed = 12",
        "frame_value = 7",
        "memory_value = 7",
        "implicit = 305419896",
        "typed = 9",
        "indexed = 73",
        "constant = 42",
    ] {
        assert_contains(&out, expected);
    }
    assert_not_contains(&out, "Error:");
}

#[test]
fn composite_struct_members_and_register_pointer_targets_can_be_read_and_written() {
    let out = at_expression_start(&[
        "print pair",
        "print pair.hi",
        "set pair.hi = -9",
        "print pair.hi",
        "print/d $rdx",
        "print ptr[0]",
        "set ptr[0] = 19",
        "print *ptr",
        "print mixed",
    ]);
    for expected in [
        "pair = {lo = 287454020, hi = 1432778632}",
        "pair.hi = 1432778632",
        "pair.hi = -9",
        "ptr[0] = 7",
        "*ptr = 19",
        "mixed = 1258308",
    ] {
        assert_contains(&out, expected);
    }
    assert_not_contains(&out, "Error:");
}

#[test]
fn bit_pieces_in_the_same_register_preserve_unrelated_bits_on_write() {
    let out = at_expression_start(&[
        "print bit_value",
        "set bit_value = 171",
        "print bit_value",
        "print/x $rcx",
    ]);
    assert_contains(&out, "bit_value = 17");
    assert_contains(&out, "bit_value = 171");
    assert_contains(&out, "$rcx = 0xa0b");
    assert_not_contains(&out, "Error:");
}

#[test]
fn register_write_preserves_upper_bytes_and_memory_write_still_works() {
    let out = at_expression_start(&[
        "set $rax = 0x1234567811223344",
        "set in_register = -1",
        "print/x $rax",
        "set memory_value = 99",
        "print *ptr",
    ]);
    assert_contains(&out, "$rax = 0x12345678ffffffff");
    assert_contains(&out, "*ptr = 99");
    assert_not_contains(&out, "Error:");
}

#[test]
fn non_addressable_variables_reject_address_of_and_watch_without_corrupting_registers() {
    let out = at_expression_start(&[
        "print &in_register",
        "watch in_register",
        "print &pair",
        "print in_register",
    ]);
    assert_eq!(
        out.matches("Variable has no single memory address").count(),
        3,
        "{out}"
    );
    assert_contains(&out, "in_register = 287454020");
}

#[test]
fn computed_and_implicit_values_are_read_only() {
    let out = at_expression_start(&[
        "set computed = 1",
        "set implicit = 1",
        "set constant = 1",
        "print computed",
        "print implicit",
        "print constant",
    ]);
    assert_eq!(
        out.matches("Cannot write a variable described as a computed or constant value")
            .count(),
        3,
        "{out}"
    );
    assert_contains(&out, "computed = 12");
    assert_contains(&out, "implicit = 305419896");
    assert_contains(&out, "constant = 42");
}

#[test]
fn unavailable_pieces_unsupported_requests_and_invalid_expressions_allow_next_commands() {
    let out = at_expression_start(&[
        "print unavailable",
        "print partial.hi",
        "print entry_value",
        "print unknown_register",
        "print bad_memory",
        "print looping",
        "print malformed",
        "print memory_value",
    ]);
    assert_contains(&out, "Variable value is unavailable at this PC");
    assert_contains(&out, "RequiresEntryValue");
    assert_contains(&out, "63");
    assert_eq!(out.matches("Error:").count(), 7, "{out}");
    assert_contains(&out, "exceeded maximum expression iterations");
    assert_contains(&out, "memory_value = 7");
}

#[test]
fn debug_frame_cfa_supports_optimized_stack_variables_without_frame_pointers() {
    let target = build_example_custom(
        "location_debug_frame",
        "location_target.c",
        &[
            "-g",
            "-gdwarf-5",
            "-O1",
            "-fomit-frame-pointer",
            "-fno-asynchronous-unwind-tables",
            "-no-pie",
        ],
    );
    let output = Command::new("readelf")
        .arg("--debug-dump=frames")
        .arg(&target)
        .output()
        .unwrap();
    assert_contains(&String::from_utf8(output.stdout).unwrap(), ".debug_frame");
    let bp = format!("break *{:#x}", symbol(&target, "location_live"));
    let out = run_script(
        &target,
        &[],
        &[
            "lang en",
            "run",
            &bp,
            "continue",
            "print stack_value",
            "set stack_value = 29",
            "print stack_value",
            "continue",
            "quit",
        ],
    );
    assert_contains(&out, "stack_value = 15");
    assert_contains(&out, "stack_value = 29");
    assert_contains(&out, "Process exited (code=0)");
    assert_not_contains(&out, "Error:");
}

#[test]
fn memory_bit_pieces_preserve_other_bits_when_sharing_the_same_byte() {
    let out = at_expression_start(&[
        "set memory_value = 0x12340007",
        "print memory_bits",
        "set memory_bits = 171",
        "print memory_bits",
        "print/x memory_value",
    ]);
    assert_contains(&out, "memory_bits = 7");
    assert_contains(&out, "memory_bits = 171");
    assert_contains(&out, "memory_value = 0x12340a0b");
    assert_not_contains(&out, "Error:");
}

#[test]
fn location_errors_are_translated_to_japanese() {
    let out = at_expression_start(&[
        "lang ja",
        "print &in_register",
        "set computed = 1",
        "print unavailable",
        "print memory_value",
    ]);
    assert_contains(&out, "単一のメモリアドレスを持ちません");
    assert_contains(&out, "計算値・定数として記述された変数には書き込めません");
    assert_contains(&out, "この停止位置では変数の値を取得できません");
    assert_contains(&out, "memory_value = 7");
}

// Each test below is a distinct session, so an error or altered register in one
// scenario cannot hide a failure in another.
mod normal_cases {
    use super::*;

    fn check(commands: &[&str], expected: &[&str]) {
        let out = at_expression_start(commands);
        for line in expected {
            assert_contains(&out, line);
        }
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn regx_location_reads_and_updates_its_named_register() {
        check(
            &[
                "set $rdi = 23",
                "print regx_value",
                "set regx_value = 41",
                "print/d $rdi",
            ],
            &["regx_value = 23", "$rdi = 41"],
        );
    }

    #[test]
    fn duplicated_stack_operand_can_be_multiplied_and_offset() {
        check(&["print stack_arithmetic"], &["stack_arithmetic = 11"]);
    }

    #[test]
    fn swap_and_drop_select_the_correct_expression_stack_operand() {
        check(&["print stack_manipulation"], &["stack_manipulation = 3"]);
    }

    #[test]
    fn dwarf_comparison_produces_a_boolean_value() {
        check(&["print dwarf_comparison"], &["dwarf_comparison = 1"]);
    }

    #[test]
    fn dereferenced_stack_pointer_resolves_a_writable_memory_location() {
        check(
            &[
                "print indirect_address",
                "set indirect_address = 58",
                "print memory_value",
            ],
            &["indirect_address = 7", "memory_value = 58"],
        );
    }

    #[test]
    fn implicit_value_pieces_form_a_struct_with_individually_readable_members() {
        check(
            &[
                "print value_pair",
                "print value_pair.lo",
                "print value_pair.hi",
            ],
            &[
                "value_pair = {lo = 1, hi = 2}",
                "value_pair.lo = 1",
                "value_pair.hi = 2",
            ],
        );
    }

    #[test]
    fn scalar_split_between_registers_can_be_read_and_written() {
        check(
            &[
                "print/x split_int",
                "set split_int = 0x12345678",
                "print/x $rax",
                "print/x $rdx",
                "print/x split_int",
            ],
            &[
                "split_int = 0x77883344",
                "$rax = 0x11225678",
                "$rdx = 0x55661234",
                "split_int = 0x12345678",
            ],
        );
    }

    #[test]
    fn register_array_element_write_preserves_the_other_element() {
        check(
            &[
                "print register_array",
                "set register_array[1] = 42",
                "print register_array[0]",
                "print register_array[1]",
            ],
            &[
                "register_array = {287454020, 1432778632}",
                "register_array[0] = 287454020",
                "register_array[1] = 42",
            ],
        );
    }

    #[test]
    fn partially_available_struct_prints_known_members_and_unknown_marker() {
        check(
            &["print partial", "print partial.lo"],
            &[
                "partial = {lo = 287454020, hi = ?}",
                "partial.lo = 287454020",
            ],
        );
    }

    #[test]
    fn conditional_breakpoint_evaluates_a_register_resident_variable() {
        let target = expression_target();
        let middle = format!(
            "break *{:#x} if in_register == 9",
            symbol(&target, "location_expr_middle")
        );
        let out = at_expression_start(&[
            "set in_register = 9",
            &middle,
            "continue",
            "print in_register",
        ]);
        assert_eq!(out.matches("Stopped at breakpoint:").count(), 2, "{out}");
        assert_contains(&out, "in_register = 9");
        assert_not_contains(&out, "Error:");
    }
}

mod error_cases {
    use super::*;

    fn rejected(command: &str, diagnostic: &str) -> String {
        let out = at_expression_start(&[command, "print/x $rax", "print memory_value"]);
        assert_eq!(out.matches("Error:").count(), 1, "{out}");
        assert_contains(&out, diagnostic);
        assert_contains(&out, "$rax = 0x11223344");
        assert_contains(&out, "memory_value = 7");
        out
    }

    #[test]
    fn expression_stack_underflow_is_reported_without_ending_the_session() {
        rejected("print underflow", "expression stack underflow");
    }

    #[test]
    fn unknown_dwarf_opcode_is_rejected_without_ending_the_session() {
        rejected("print illegal_opcode", "unknown expression opcode: 0xff");
    }

    #[test]
    fn branch_outside_expression_is_rejected_without_ending_the_session() {
        rejected("print invalid_branch", "invalid expression branch target");
    }

    #[test]
    fn tls_location_request_is_explicitly_rejected() {
        rejected("print tls_value", "RequiresTls");
    }

    #[test]
    fn address_index_past_debug_addr_section_is_reported() {
        rejected("print missing_index", "unexpected end of input");
    }

    #[test]
    fn unknown_base_type_in_a_typed_expression_is_reported() {
        rejected(
            "print unknown_type",
            "Cannot resolve the base type referenced by a DWARF expression",
        );
    }

    #[test]
    fn register_piece_beyond_register_width_is_unavailable() {
        rejected(
            "print outside_register",
            "Variable value is unavailable at this PC",
        );
    }

    #[test]
    fn writing_an_unavailable_struct_member_keeps_available_members_unchanged() {
        rejected(
            "set partial.hi = 99",
            "Variable value is unavailable at this PC",
        );
    }

    #[test]
    fn readonly_tail_piece_rejects_write_before_changing_the_first_register_piece() {
        rejected(
            "set readonly_split = 0",
            "Cannot write a variable described as a computed or constant value",
        );
    }

    #[test]
    fn implicit_pointer_location_is_explicitly_rejected() {
        rejected("print implicit_pointer", "ImplicitPointer");
    }
}

mod boundary_cases {
    use super::*;

    #[test]
    fn location_list_has_no_value_one_byte_before_its_first_range() {
        let target = expression_target();
        let before = format!(
            "set $rip = {:#x}",
            symbol(&target, "location_expr_start") - 1
        );
        let out = at_expression_start(&[&before, "print gap", "print in_register"]);
        assert_eq!(out.matches("Error:").count(), 1, "{out}");
        assert_contains(&out, "Variable value is unavailable at this PC");
        assert_contains(&out, "in_register = 287454020");
    }

    #[test]
    fn location_list_includes_its_exact_start_address() {
        let out = at_expression_start(&["print gap", "print default_value"]);
        assert_contains(&out, "gap = 287454020");
        assert_contains(&out, "default_value = 287454020");
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn adjacent_location_ranges_select_the_second_register_at_the_shared_endpoint() {
        let out = at_expression_start(&["stepi", "print moving", "print gap"]);
        assert_contains(&out, "moving = 1432778632");
        assert_not_contains(&out, "moving = 287454020");
        assert_eq!(out.matches("Error:").count(), 1, "{out}");
        assert_contains(&out, "Variable value is unavailable at this PC");
    }

    #[test]
    fn final_location_endpoint_is_excluded_and_uses_default_when_present() {
        let out = at_expression_start(&["stepi", "stepi", "print moving", "print default_value"]);
        assert_eq!(out.matches("Error:").count(), 1, "{out}");
        assert_contains(&out, "Variable value is unavailable at this PC");
        assert_contains(&out, "default_value = 9");
    }

    #[test]
    fn minimum_unsigned_byte_clears_only_the_target_bit_pieces() {
        let out = at_expression_start(&[
            "set $rcx = 0x12345678",
            "set bit_value = 0",
            "print bit_value",
            "print/x $rcx",
        ]);
        assert_contains(&out, "bit_value = 0");
        assert_contains(&out, "$rcx = 0x12345070");
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn maximum_unsigned_byte_sets_only_the_target_bit_pieces() {
        let out = at_expression_start(&[
            "set $rcx = 0x12345678",
            "set bit_value = 255",
            "print bit_value",
            "print/x $rcx",
        ]);
        assert_contains(&out, "bit_value = 255");
        assert_contains(&out, "$rcx = 0x12345f7f");
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn minimum_signed_int_is_sign_extended_when_read_from_a_register() {
        let out = at_expression_start(&[
            "set in_register = -2147483648",
            "print in_register",
            "print/x $rax",
        ]);
        assert_contains(&out, "in_register = -2147483648");
        assert_contains(&out, "$rax = 0x80000000");
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn maximum_signed_int_round_trips_through_a_register_location() {
        let out = at_expression_start(&[
            "set in_register = 2147483647",
            "print in_register",
            "print/x $rax",
        ]);
        assert_contains(&out, "in_register = 2147483647");
        assert_contains(&out, "$rax = 0x7fffffff");
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn bit_piece_can_read_the_last_bit_of_a_64_bit_register() {
        let out = at_expression_start(&[
            "print highest_bit",
            "set $rax = -9223372036854775807 - 1",
            "print highest_bit",
        ]);
        assert_contains(&out, "highest_bit = 0");
        assert_contains(&out, "highest_bit = 1");
        assert_not_contains(&out, "Error:");
    }

    #[test]
    fn zero_length_piece_does_not_consume_bits_of_the_following_piece() {
        let out = at_expression_start(&[
            "print empty_piece",
            "set empty_piece = 0",
            "print/x $rdx",
            "print/x $rax",
        ]);
        assert_contains(&out, "empty_piece = 1432778632");
        assert_contains(&out, "$rdx = 0x0");
        assert_contains(&out, "$rax = 0x11223344");
        assert_not_contains(&out, "Error:");
    }
}
