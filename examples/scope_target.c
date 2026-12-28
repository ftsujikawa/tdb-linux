/*
 * ローカル変数の `watch` が、関数から戻った時点で自動的に削除されることを
 * 確認するためのテスト対象。引数で動作を選ぶ。
 */
#include <pthread.h>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

volatile int sink;

/* 続けて呼ぶと、ローカル変数は前回と同じ場所に置かれる。 */
int total(int n) {
    static int calls;
    volatile int sum = 0; /* total body */
    sum += n;
    calls++;
    return sum; /* total end */
}

/* 7番目の引数は、呼び出し元のフレームに置かれる。 */
int seventh(int a, int b, int c, int d, int e, int f, int g) {
    g += a + b + c + d + e + f; /* seventh body */
    return g;
}

/* 内側の呼び出しも、外側の呼び出しと同じアドレスへ戻る。 */
int factorial(int n) {
    volatile int result = 1; /* factorial body */
    if (n > 1)
        result = n * factorial(n - 1);
    return result;
}

int outer(int depth);

int inner(int depth) {
    volatile int local = depth; /* inner body */
    if (depth > 0) {
        outer(depth - 1); /* nested call */
        local += 10;      /* after nested call */
    }
    return local;
}

int outer(int depth) {
    int value = inner(depth);
    return value + 1; /* outer end */
}

void *allocate(void) {
    volatile int size = 24; /* allocate body */
    void *block = malloc(size);
    size = 0;
    return block;
}

volatile int watching;
volatile int passes;
volatile int finished;

/* 最初のスレッドは、もう片方が同じ場所を5回通り終わるまで戻らない。 */
int visit(long id) {
    volatile int seen = 0;
    if (id == 1) {
        seen = 1; /* first thread */
        watching = 1;
        while (passes < 5)
            usleep(1000);
    }
    return seen;
}

void *visitor(void *arg) {
    long id = (long)arg;
    while (id != 1 && !watching)
        usleep(1000);
    for (int i = 0; i < (id == 1 ? 1 : 5); i++) {
        visit(id);
        passes++;
    }
    while (id != 1 && !finished)
        usleep(1000);
    return NULL;
}

jmp_buf escape;

void jump_out(void) {
    volatile int skipped = 1; /* jump body */
    longjmp(escape, skipped);
}

/* 抜けた関数と同じ場所を上書きする。 */
int overwrite(int n) {
    volatile int cells[64];
    for (int i = 0; i < 64; i++)
        cells[i] = n;
    return cells[n];
}

pid_t spawn(void) {
    volatile int before = 1; /* spawn body */
    pid_t child = fork();
    /* 子が動き出してから親が戻り、その後で子が同じ場所へ戻る。 */
    usleep(child == 0 ? 400000 : 100000);
    return child;
}

int main(int argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "";
    if (!strcmp(mode, "total")) {
        sink = total(1);
        sink = total(2);
    } else if (!strcmp(mode, "seventh")) {
        sink = seventh(1, 2, 3, 4, 5, 6, 7);
    } else if (!strcmp(mode, "factorial")) {
        sink = factorial(3);
    } else if (!strcmp(mode, "nested")) {
        sink = outer(1);
    } else if (!strcmp(mode, "longjmp")) {
        if (setjmp(escape) == 0) {
            jump_out();
            return 1; /* longjmp で抜けるため、ここへは戻らない。 */
        }
        sink = overwrite(5);
    } else if (!strcmp(mode, "leak")) {
        void *block = allocate();
        sink = block != NULL;
    } else if (!strcmp(mode, "threads")) {
        pthread_t first, second;
        pthread_create(&second, NULL, visitor, (void *)2);
        pthread_create(&first, NULL, visitor, (void *)1);
        pthread_join(first, NULL);
        finished = 1;
        pthread_join(second, NULL);
    } else if (!strcmp(mode, "fork")) {
        pid_t child = spawn();
        if (child == 0)
            _exit(3);
        int status = 0;
        waitpid(child, &status, 0);
        return WIFEXITED(status) && WEXITSTATUS(status) == 3 ? 0 : 1;
    }
    return 0;
}
