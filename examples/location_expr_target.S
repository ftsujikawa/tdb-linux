/* Deterministic DWARF 5 descriptions for expression/piece regression tests. */
.text
.globl main
.type main,@function
main:
.cfi_startproc
    pushq %rbp
.cfi_def_cfa_offset 16
.cfi_offset %rbp,-16
    movq %rsp,%rbp
.cfi_def_cfa_register %rbp
/* DW_CFA_def_cfa_expression: DW_OP_breg6 +16. */
.cfi_escape 0x0f,2,0x76,0x10
    subq $32,%rsp
    call register_frame
    call value_frame
    call missing_frame
    call unavailable_frame
    call no_cfi_frame
    movl $0x11223344,%eax
    movl $0x55667788,%edx
    movl $0x101,%ecx
    movl $7,-4(%rbp)
    leaq -4(%rbp),%rsi
    movq %rsi,-16(%rbp)
.globl location_expr_start
location_expr_start:
    nop
.globl location_expr_middle
location_expr_middle:
    nop
.globl location_expr_end
location_expr_end:
    xorl %eax,%eax
    leave
.cfi_def_cfa %rsp,8
    ret
.cfi_endproc
.Lmain_end:
.size main,.-main

/* Functions whose frame bases use different kinds of DWARF locations.
 * Each keeps \value in its only local variable, frame_local. */
.macro frame_function name, value
.globl \name
.type \name,@function
\name:
    pushq %rbp
    movq %rsp,%rbp
    subq $16,%rsp
    movl $\value,-4(%rbp)
.globl \name\()_live
\name\()_live:
    nop
    leave
    ret
.L\name\()_end:
.size \name,.-\name
.endm
.macro frame_function_with_cfi name, value
.cfi_startproc
    frame_function \name,\value
.cfi_endproc
.endm
    frame_function_with_cfi register_frame,31
    frame_function_with_cfi value_frame,32
    frame_function_with_cfi missing_frame,33
    frame_function_with_cfi unavailable_frame,34
/* Without CFI, the CFA falls back to %rbp+16. */
    frame_function no_cfi_frame,35
.data
.Lstatic_memory:
.long 73

.section .debug_abbrev,"",@progbits
.Labbrev:
/* CU: low_pc, addr_base, loclists_base */
.uleb128 1
.uleb128 0x11
.byte 1
.uleb128 0x11
.uleb128 0x01
.uleb128 0x73
.uleb128 0x17
.uleb128 0x8c
.uleb128 0x17
.byte 0,0
/* subprogram: name, low_pc, high_pc, frame_base */
.uleb128 2
.uleb128 0x2e
.byte 1
.uleb128 0x03
.uleb128 0x08
.uleb128 0x11
.uleb128 0x01
.uleb128 0x12
.uleb128 0x07
.uleb128 0x40
.uleb128 0x18
.byte 0,0
/* subprogram without frame_base: name, low_pc, high_pc */
.uleb128 12
.uleb128 0x2e
.byte 1
.uleb128 0x03
.uleb128 0x08
.uleb128 0x11
.uleb128 0x01
.uleb128 0x12
.uleb128 0x07
.byte 0,0
/* variable: name, type, exprloc */
.uleb128 3
.uleb128 0x34
.byte 0
.uleb128 0x03
.uleb128 0x08
.uleb128 0x49
.uleb128 0x13
.uleb128 0x02
.uleb128 0x18
.byte 0,0
/* base type: name, encoding, size */
.uleb128 4
.uleb128 0x24
.byte 0
.uleb128 0x03
.uleb128 0x08
.uleb128 0x3e
.uleb128 0x0b
.uleb128 0x0b
.uleb128 0x0b
.byte 0,0
/* struct: name, size */
.uleb128 5
.uleb128 0x13
.byte 1
.uleb128 0x03
.uleb128 0x08
.uleb128 0x0b
.uleb128 0x0b
.byte 0,0
/* member: name, type, byte offset */
.uleb128 6
.uleb128 0x0d
.byte 0
.uleb128 0x03
.uleb128 0x08
.uleb128 0x49
.uleb128 0x13
.uleb128 0x38
.uleb128 0x0b
.byte 0,0
/* pointer type */
.uleb128 7
.uleb128 0x0f
.byte 0
.uleb128 0x49
.uleb128 0x13
.byte 0,0
/* variable with loclistx */
.uleb128 8
.uleb128 0x34
.byte 0
.uleb128 0x03
.uleb128 0x08
.uleb128 0x49
.uleb128 0x13
.uleb128 0x02
.uleb128 0x22
.byte 0,0
/* constant variable */
.uleb128 9
.uleb128 0x34
.byte 0
.uleb128 0x03
.uleb128 0x08
.uleb128 0x49
.uleb128 0x13
.uleb128 0x1c
.uleb128 0x0f
.byte 0,0
/* array: element type */
.uleb128 10
.uleb128 0x01
.byte 1
.uleb128 0x49
.uleb128 0x13
.byte 0,0
/* subrange: count */
.uleb128 11
.uleb128 0x21
.byte 0
.uleb128 0x37
.uleb128 0x0b
.byte 0,0
.byte 0

.section .debug_info,"",@progbits
.Lcu:
.long .Lcu_end-.Lcu_header
.Lcu_header:
.short 5
.byte 1,8
.long .Labbrev
.uleb128 1
.quad main
.long .Laddr_entries
.long .Lloc_offsets
.uleb128 2
.asciz "main"
.quad main
.quad .Lmain_end-main
.uleb128 1
.byte 0x9c /* call_frame_cfa */
.macro var name, type, bytes:vararg
.uleb128 3
.asciz "\name"
.long \type-.Lcu
.uleb128 992f-991f
991:
.byte \bytes
992:
.endm
var in_register,.Lint,0x50
var pair,.Lpair,0x50,0x93,4,0x51,0x93,4
var mixed,.Lint,0x50,0x93,2,0x76,0x7c,0x93,2
var bit_value,.Lbyte,0x52,0x9d,4,0,0x52,0x9d,4,8
var computed,.Lint,0x76,0x7c,0x94,4,0x35,0x22,0x9f
var memory_value,.Lint,0x76,0x7c,0x23,0
var frame_value,.Lint,0x91,0x6c
var memory_bits,.Lbyte,0x76,0x7c,0x9d,4,0,0x76,0x7c,0x9d,4,8
var ptr,.Lpointer,0x54
var implicit,.Lint,0x9e,4,0x78,0x56,0x34,0x12
var unavailable,.Lint,0x93,4
var partial,.Lpair,0x50,0x93,4,0x93,4
var looping,.Lint,0x2f,0xfd,0xff
var unknown_register,.Lint,0x90,63
var entry_value,.Lint,0xa3,1,0x55,0x9f
var bad_memory,.Lint,0x30,0x06,0x9f
var malformed,.Lint,0x76
var indexed,.Lint,0xa1,0
/* Additional normal, error, and boundary descriptions. */
var regx_value,.Lint,0x90,5
var stack_arithmetic,.Lint,0x33,0x12,0x1e,0x23,2,0x9f
var stack_manipulation,.Lint,0x32,0x33,0x16,0x13,0x9f
var dwarf_comparison,.Lint,0x35,0x33,0x2b,0x9f
var indirect_address,.Lint,0x76,0x70,0x06
var value_pair,.Lpair,0x9e,4,1,0,0,0,0x93,4,0x9e,4,2,0,0,0,0x93,4
var split_int,.Lint,0x50,0x93,2,0x51,0x93,2
var register_array,.Larray,0x50,0x93,4,0x51,0x93,4
var underflow,.Lint,0x22
var illegal_opcode,.Lint,0xff
var invalid_branch,.Lint,0x2f,0xff,0x7f
var tls_value,.Lint,0x30,0x9b
var missing_index,.Lint,0xa1,99
var unknown_type,.Lint,0xa4,1,1,1,0x9f
var outside_register,.Lbyte,0x50,0x9d,8,64
var readonly_split,.Lint,0x50,0x93,2,0x9e,2,0x88,0x77,0x93,2
var implicit_pointer,.Lpointer,0xa0,0,0,0,0,0
var highest_bit,.Lbyte,0x50,0x9d,1,63,0x30,0x9f,0x9d,7,0
var empty_piece,.Lint,0x50,0x93,0,0x51,0x93,4
/* Addresses near the end of the address space, and shifts at the word size. */
var last_address,.Lpair,0x0e,0xfb,0xff,0xff,0xff,0xff,0xff,0xff,0xff
var past_address,.Lpair,0x0e,0xfc,0xff,0xff,0xff,0xff,0xff,0xff,0xff
var shift_63,.Lulong,0x31,0x08,63,0x24,0x9f
var shift_64,.Lulong,0x31,0x08,64,0x24,0x9f
var divide_by_zero,.Lint,0x31,0x30,0x1b,0x9f
var instruction_pointer,.Lulong,0x80,0,0x9f
/* XMM registers: DWARF 17-32. 33 is the first number after them. */
var xmm_double,.Ldouble,0x61
var xmm_neighbor,.Ldouble,0x62
var xmm_float,.Lfloat,0x61
var xmm_words,.Larray,0x61
var xmm_last,.Ldouble,0x90,32
var after_xmm,.Ldouble,0x90,33
/* DW_OP_const_type for each base type, followed by optional operators. */
.macro typed name, type, base, data, size, value, operators:vararg
.uleb128 3
.asciz "\name"
.long \type-.Lcu
.uleb128 992f-991f
991:
.byte 0xa4
.uleb128 \base-.Lcu
.byte \size
\data \value
\operators
.byte 0x9f
992:
.endm
.macro operand base, data, size, value
.byte 0xa4
.uleb128 \base-.Lcu
.byte \size
\data \value
.endm
typed i8_value,.Lschar,.Lint8,.byte,1,-5
typed i8_min,.Lschar,.Lint8,.byte,1,-128
typed i8_max,.Lschar,.Lint8,.byte,1,127
typed u8_value,.Lbyte,.Luint8,.byte,1,200
typed u8_max,.Lbyte,.Luint8,.byte,1,255
typed i16_value,.Lshort,.Lshort,.short,2,-300
typed i16_min,.Lshort,.Lshort,.short,2,-32768
typed i16_max,.Lshort,.Lshort,.short,2,32767
typed u16_value,.Lushort,.Lushort,.short,2,60000
typed u16_max,.Lushort,.Lushort,.short,2,65535
typed u32_value,.Luint,.Luint,.long,4,4000000000
typed u32_max,.Luint,.Luint,.long,4,0xffffffff
typed i64_value,.Llong,.Llong,.quad,8,-5000000000
typed i64_min,.Llong,.Llong,.quad,8,0x8000000000000000
typed i64_max,.Llong,.Llong,.quad,8,0x7fffffffffffffff
typed u64_max,.Lulong,.Lulong,.quad,8,0xffffffffffffffff
typed f32_value,.Lfloat,.Lfloat,.float,4,1.5
typed f64_value,.Ldouble,.Ldouble,.double,8,-2.25
typed f64_infinity,.Ldouble,.Ldouble,.quad,8,0x7ff0000000000000
typed f64_nan,.Ldouble,.Ldouble,.quad,8,0x7ff8000000000000
typed f64_negative_zero,.Ldouble,.Ldouble,.quad,8,0x8000000000000000
/* A 2-byte value cannot fill a 4-byte variable. */
typed narrow_value,.Lint,.Lshort,.short,2,7
.macro binary_double value, opcode
operand .Ldouble,.double,8,\value
.byte \opcode
.endm
.macro convert base
.byte 0xa8
.uleb128 \base-.Lcu
.endm
typed f64_sum,.Ldouble,.Ldouble,.double,8,1.5,binary_double 2.25,0x22
typed type_mismatch,.Ldouble,.Lint,.long,4,1,binary_double 2.25,0x22
typed float_shift,.Ldouble,.Ldouble,.double,8,1.5,binary_double 1.0,0x24
typed int_to_double,.Ldouble,.Lint,.long,4,3,convert .Ldouble
/* Signed operands must keep their sign when converted to floating point. */
typed negative_i8_to_double,.Ldouble,.Lint8,.byte,1,-128,convert .Ldouble
typed negative_i32_to_double,.Ldouble,.Lint,.long,4,-3,convert .Ldouble
typed minimum_i32_to_double,.Ldouble,.Lint,.long,4,0x80000000,convert .Ldouble
typed minimum_i64_to_double,.Ldouble,.Llong,.quad,8,0x8000000000000000,convert .Ldouble
typed negative_i16_to_float,.Lfloat,.Lshort,.short,2,-300,convert .Lfloat
typed maximum_u32_to_double,.Ldouble,.Luint,.long,4,0xffffffff,convert .Ldouble
typed maximum_u64_to_double,.Ldouble,.Lulong,.quad,8,0xffffffffffffffff,convert .Ldouble
typed zero_to_double,.Ldouble,.Lint,.long,4,0,convert .Ldouble
typed negative_float_to_double,.Ldouble,.Lfloat,.float,4,-1.5,convert .Ldouble
/* Branch over one conversion and into another: both targets must move.
 * -3; lit1; bra 2f; convert; (skipped) neg; 2: convert; neg */
.macro branching_operators
.byte 0x31,0x28
.short 992f-991f
991:
    convert .Ldouble
.byte 0x1f
992:
    convert .Ldouble
.byte 0x1f
.endm
.macro branching_conversion
.uleb128 3
.asciz "branching_conversion"
.long .Ldouble-.Lcu
.uleb128 996f-995f
995:
    operand .Lint,.long,4,-3
    branching_operators
.byte 0x9f
996:
.endm
branching_conversion
/* Character and boolean base types as typed operands. */
typed signed_char_operand,.Lschar,.Lschar,.byte,1,-128
typed unsigned_char_operand,.Lbyte,.Lbyte,.byte,1,255
typed char_to_double,.Ldouble,.Lschar,.byte,1,-5,convert .Ldouble
typed char16_operand,.Lushort,.Lchar16,.short,2,65535
typed bool_operand,.Lbyte,.Lbool,.byte,1,1
typed converted_255,.Lbyte,.Lint,.long,4,255,convert .Luint8
typed converted_256,.Lbyte,.Lint,.long,4,256,convert .Luint8
/* DW_OP_deref_type and DW_OP_regval_type. */
.macro typed_access name, type, base, bytes:vararg
.uleb128 3
.asciz "\name"
.long \type-.Lcu
.uleb128 992f-991f
991:
.byte \bytes
.uleb128 \base-.Lcu
.byte 0x9f
992:
.endm
typed_access deref_i32,.Lint,.Lint,0x76,0x7c,0xa6,4
typed_access deref_null,.Lint,.Lint,0x30,0xa6,4
typed_access regval_double,.Ldouble,.Ldouble,0xa5,17
/* Typed constant references the CU-local base type. */
.uleb128 3
.asciz "typed"
.long .Lint-.Lcu
.uleb128 .Ltyped_end-.Ltyped
.Ltyped:
.byte 0xa4
.uleb128 .Lint-.Lcu
.byte 4
.long 9
.byte 0x9f
.Ltyped_end:
.uleb128 8
.asciz "moving"
.long .Lint-.Lcu
.uleb128 0
.uleb128 8
.asciz "gap"
.long .Lint-.Lcu
.uleb128 1
.uleb128 8
.asciz "default_value"
.long .Lint-.Lcu
.uleb128 2
.uleb128 9
.asciz "constant"
.long .Lint-.Lcu
.uleb128 42
.byte 0 /* end subprogram */
.macro frame_die name, bytes:vararg
.uleb128 2
.asciz "\name"
.quad \name
.quad .L\name\()_end-\name
.uleb128 992f-991f
991:
.byte \bytes
992:
var frame_local,.Lint,0x91,0x7c
.byte 0
.endm
frame_die register_frame,0x56
frame_die value_frame,0x76,0,0x9f
frame_die unavailable_frame,0x93,8
.uleb128 2
.asciz "no_cfi_frame"
.quad no_cfi_frame
.quad .Lno_cfi_frame_end-no_cfi_frame
.uleb128 1
.byte 0x9c
var frame_local,.Lint,0x91,0x6c
.byte 0
.uleb128 12
.asciz "missing_frame"
.quad missing_frame
.quad .Lmissing_frame_end-missing_frame
var frame_local,.Lint,0x91,0x7c
.byte 0
.Lint:
.uleb128 4
.asciz "int"
.byte 5,4
.Lbyte:
.uleb128 4
.asciz "unsigned char"
.byte 8,1
.Lschar:
.uleb128 4
.asciz "signed char"
.byte 6,1
.Lshort:
.uleb128 4
.asciz "short"
.byte 5,2
.Lushort:
.uleb128 4
.asciz "unsigned short"
.byte 7,2
.Luint:
.uleb128 4
.asciz "unsigned int"
.byte 7,4
.Llong:
.uleb128 4
.asciz "long"
.byte 5,8
.Lulong:
.uleb128 4
.asciz "unsigned long"
.byte 7,8
.Lfloat:
.uleb128 4
.asciz "float"
.byte 4,4
.Ldouble:
.uleb128 4
.asciz "double"
.byte 4,8
/* 8-bit types with the plain integer encodings, for typed operands. */
.Lchar16:
.uleb128 4
.asciz "char16_t"
.byte 0x10,2
.Lbool:
.uleb128 4
.asciz "_Bool"
.byte 2,1
.Lint8:
.uleb128 4
.asciz "int8"
.byte 5,1
.Luint8:
.uleb128 4
.asciz "uint8"
.byte 7,1
.Lpointer:
.uleb128 7
.long .Lint-.Lcu
.Lpair:
.uleb128 5
.asciz "Pair"
.byte 8
.uleb128 6
.asciz "lo"
.long .Lint-.Lcu
.byte 0
.uleb128 6
.asciz "hi"
.long .Lint-.Lcu
.byte 4
.byte 0
.Larray:
.uleb128 10
.long .Lint-.Lcu
.uleb128 11
.byte 2
.byte 0
.byte 0 /* end CU */
.Lcu_end:

.section .debug_addr,"",@progbits
.long .Laddr_end-.Laddr_header
.Laddr_header:
.short 5
.byte 8,0
.Laddr_entries:
.quad .Lstatic_memory
.Laddr_end:

.section .debug_loclists,"",@progbits
.long .Lloc_end-.Lloc_header
.Lloc_header:
.short 5
.byte 8,0
.long 3
.Lloc_offsets:
.long .Lmoving-.Lloc_offsets
.long .Lgap-.Lloc_offsets
.long .Ldefault-.Lloc_offsets
.Lmoving:
.byte 4 /* DW_LLE_offset_pair */
.uleb128 location_expr_start-main
.uleb128 location_expr_middle-main
.uleb128 1
.byte 0x50
.byte 4
.uleb128 location_expr_middle-main
.uleb128 location_expr_end-main
.uleb128 1
.byte 0x51
.byte 0
.Lgap:
.byte 4
.uleb128 location_expr_start-main
.uleb128 location_expr_middle-main
.uleb128 1
.byte 0x50
.byte 0
.Ldefault:
.byte 5 /* DW_LLE_default_location, deliberately before the specific range */
.uleb128 2
.byte 0x39,0x9f /* lit9; stack_value */
.byte 4
.uleb128 location_expr_start-main
.uleb128 location_expr_middle-main
.uleb128 1
.byte 0x50
.byte 0
.Lloc_end:
.section .note.GNU-stack,"",@progbits
