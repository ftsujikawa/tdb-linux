/* Optimized DWARF location-list fixture: keep live values in registers and
 * a volatile local on the stack, without requiring a frame pointer. */
volatile int location_sink;

__attribute__((noinline, noclone))
int inspect_locations(int input, int *ptr, double scalar)
{
    int computed = input + 7;
    volatile int stack_value = input * 3;
    __asm__ volatile(
        ".globl location_live\n.type location_live,@function\nlocation_live:\n\tnop"
        : "+r"(input), "+r"(computed), "+x"(scalar)
        : "r"(ptr), "m"(stack_value)
        : "memory");
    input += 100;
    __asm__ volatile(
        ".globl location_later\n.type location_later,@function\nlocation_later:\n\tnop"
        : "+r"(input), "+r"(computed), "+x"(scalar)
        : "r"(ptr), "m"(stack_value)
        : "memory");
    return input + computed + stack_value + ptr[1] + (int)scalar;
}

int main(void)
{
    int values[] = {10, 20};
    location_sink = inspect_locations(5, values, 1.5);
    return 0;
}
