/*
 * `step`/`next` の途中でブレークポイントに到達する場合を確認するための
 * テストプログラム。
 */
#include <stdlib.h>

int compare(const void *a, const void *b) {
    return *(const int *)a - *(const int *)b; /* callback body */
}

/* 1行に複数の命令を置き、行の途中にブレークポイントを設置できるようにする。 */
int twice(int v) { int r = v * 2; return r; } /* one-line body */

int main(void) {
    int values[2] = {2, 1};
    int first = twice(1);
    int second = twice(2);
    qsort(values, 2, sizeof values[0], compare); /* calls back */
    return values[0] == 1 && first + second == 6 ? 0 : 1; /* after qsort */
}
