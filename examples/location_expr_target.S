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
.Lint:
.uleb128 4
.asciz "int"
.byte 5,4
.Lbyte:
.uleb128 4
.asciz "unsigned char"
.byte 8,1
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
