/*
 * 末尾呼び出し(`call` ではなく `jmp`)でデバッグ情報の無い関数へ移る場合の
 * `next` を確認するためのテストプログラム。引数なしなら qsort、引数が
 * あれば _exit(7) を末尾呼び出しする。
 */
#include <stdlib.h>
#include <unistd.h>

int compare(const void *a, const void *b) {
    return *(const int *)a - *(const int *)b; /* callback body */
}

__attribute__((naked)) void tail_sort(int *values, size_t count, size_t size,
                                      int (*cmp)(const void *, const void *)) {
    __asm__("jmp qsort@PLT"); /* tail call */
}

__attribute__((naked)) void tail_exit(int code) {
    __asm__("jmp _exit@PLT"); /* tail exit */
}

int main(int argc, char **argv) {
    int values[2] = {2, 1};
    if (argc > 1) {
        tail_exit(7); /* enters tail_exit */
    }
    tail_sort(values, 2, sizeof values[0], compare); /* enters tail_sort */
    return values[0] == 1 ? 0 : 1; /* after tail call */
}
