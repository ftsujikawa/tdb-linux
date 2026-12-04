/*
 * Test program for tdb memory leak tracking (leak on).
 *
 * Expected result after "leak on" + "run" + "continue":
 *   leaks  -> 2 leaks, 360 bytes total
 *     - malloc(200)          200 bytes
 *     - calloc(10, 16)       160 bytes
 *
 * Usage:
 *   gcc -g -O0 -o examples/leak_target examples/leak_target.c
 *   tdb examples/leak_target
 *   (tdb) leak on
 *   (tdb) run
 *   (tdb) continue
 *   (tdb) leaks
 */
#include <stdio.h>
#include <stdlib.h>

int main(void)
{
    void *ok = malloc(100);
    void *leak_a = malloc(200);
    void *leak_b = calloc(10, 16);

    if (!ok || !leak_a || !leak_b) {
        fprintf(stderr, "allocation failed\n");
        return 1;
    }

    free(ok);

    /* leak_a and leak_b are intentionally not freed. */
    (void)leak_a;
    (void)leak_b;

    printf("done: expect 2 leaks (200 + 160 bytes)\n");
    return 0;
}
