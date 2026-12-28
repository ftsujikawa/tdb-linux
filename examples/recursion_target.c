/*
 * 再帰の奥で同じ戻りアドレスを通っても、`next`/`nexti`/`up`/`step` が
 * 元の呼び出しまで戻ってから停止することを確認するためのテスト対象。
 */
#include <stdlib.h>

int countdown(int n) {
    int result = 0; /* countdown body */
    if (n > 0)
        result = countdown(n - 1); /* recursive call */
    result += n;                   /* after recursive call */
    return result;
}

int level;

void sort(int depth);

/* qsort から呼ばれ、同じ場所から qsort をもう一度呼び出す。 */
int compare(const void *a, const void *b) {
    if (level > 0)
        sort(level - 1);
    return *(const int *)a - *(const int *)b;
}

void sort(int depth) {
    int values[2] = {2, 1};
    level = depth;
    qsort(values, 2, sizeof values[0], compare); /* library call */
    level = values[0] - 1;                       /* after library call */
}

int main(void) {
    int total = countdown(3);
    sort(2);
    return total == 6 ? 0 : 1;
}
