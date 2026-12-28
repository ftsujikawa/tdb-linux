/*
 * `fork` した親子の片方が動いている間に `break`/`delete` しても、動いて
 * いる側に反映されることを確認するためのテスト対象。
 * 子プロセスは、`work` の先頭付近に `int3` が残っていれば終了コード4、
 * 残っていなければ3で終了する。
 */
#include <pthread.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

volatile int count;

void work(void) {
    count++; /* work body */
}

void parent_ready(void) {
    count = 0; /* parent ready */
}

void child_ready(void) {
    count = 0; /* child ready */
}

static int has_breakpoint(void) {
    const volatile unsigned char *code = (const volatile unsigned char *)work;
    for (int i = 0; i < 12; i++)
        if (code[i] == 0xcc)
            return 1;
    return 0;
}

static void wait_a_little(void) {
    for (int i = 0; i < 400; i++)
        usleep(1000);
}

static void *child_main(void *arg) {
    wait_a_little();
    int patched = has_breakpoint();
    work();
    _exit(patched ? 4 : 3);
    return arg;
}

int main(int argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "";
    pid_t child = fork();
    if (child == 0) {
        if (!strcmp(mode, "child")) {
            usleep(100000);
            child_ready();
            _exit(3);
        }
        if (!strcmp(mode, "thread")) {
            /* 子プロセスのメインスレッドだけが先に終わる。 */
            pthread_t thread;
            pthread_create(&thread, NULL, child_main, NULL);
            pthread_exit(NULL);
        }
        child_main(NULL);
    }
    if (!strcmp(mode, "child")) {
        wait_a_little();
        work();
    } else {
        usleep(100000);
        parent_ready();
    }
    int status = 0;
    waitpid(child, &status, 0);
    return WIFEXITED(status) ? WEXITSTATUS(status) : 1;
}
