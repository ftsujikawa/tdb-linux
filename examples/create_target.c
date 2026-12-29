/*
 * `step`/`next` の実行中に、新しいスレッドやプロセスが作られても、止まらずに
 * 動き出すことを確認するためのテスト対象。
 */
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

volatile int count;

void *worker(void *arg) {
    count++;
    return arg;
}

/* メインスレッドが待っている間に、別のスレッドを作る。 */
void *spawner(void *arg) {
    pthread_t thread;
    usleep(100000);
    pthread_create(&thread, NULL, worker, NULL);
    pthread_join(thread, NULL);
    return arg;
}

int threads(void) {
    pthread_t thread;
    pthread_create(&thread, NULL, worker, NULL); /* first line */
    pthread_join(thread, NULL);
    pthread_create(&thread, NULL, spawner, NULL);
    pthread_join(thread, NULL);
    return count;
}

int processes(void) {
    int status = 0;
    pid_t child = fork(); /* first line of processes */
    if (child == 0) {
        usleep(300000); /* 親が次の行に進むのを待つ。 */
        _exit(3);
    }
    waitid(P_PID, child, NULL, WEXITED | WNOWAIT);
    status = system("exit 4");
    return WEXITSTATUS(status);
}

/* 相手のスレッドが指定されていれば、その終了を待つ。 */
void wait_for(pthread_t *other) {
    if (other)
        pthread_join(*other, NULL);
}

void visit(pthread_t *other) {
    wait_for(other); /* shared call */
    count++;
}

/* メインスレッドが `wait_for` で待っている間に、同じ行を通る。 */
void *visitor(void *arg) {
    int i;
    usleep(300000);
    for (i = 0; i < 3; i++)
        visit(NULL);
    return arg;
}

int shared(void) {
    pthread_t thread;
    pthread_create(&thread, NULL, visitor, NULL);
    visit(&thread);
    return count;
}

void *raiser(void *arg) {
    usleep(100000);
    pthread_kill(pthread_self(), SIGUSR1);
    return arg;
}

int signals(void) {
    pthread_t thread;
    pthread_create(&thread, NULL, raiser, NULL);
    pthread_join(thread, NULL); /* join raiser */
    return 6;
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "fork"))
        return processes();
    if (argc > 1 && !strcmp(argv[1], "shared"))
        return shared();
    if (argc > 1 && !strcmp(argv[1], "signal"))
        return signals();
    return threads();
}
