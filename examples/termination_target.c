/*
 * tdb が待っていない間や、他のスレッドが残っている間にプロセスが終了しても、
 * 終了に気付くことを確認するためのテスト対象。
 */
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

static const char *mode;

void ready(void) {
    /* stopped here */
}

static void end_process(void) {
    if (strstr(mode, "kill"))
        kill(getpid(), SIGKILL);
    exit(5);
}

static void *idle(void *arg) {
    for (;;)
        usleep(1000);
    return arg;
}

static void *end_later(void *arg) {
    usleep(400000); /* メインスレッドが `ready` で停止するのを待つ。 */
    end_process();
    return arg;
}

int main(int argc, char **argv) {
    pthread_t thread;
    mode = argc > 1 ? argv[1] : "";
    if (!strncmp(mode, "main-", 5)) {
        pthread_create(&thread, NULL, idle, NULL);
        pthread_create(&thread, NULL, idle, NULL);
        usleep(50000);
        end_process(); /* ends with other threads */
    }
    if (!strncmp(mode, "other-", 6)) {
        pthread_create(&thread, NULL, end_later, NULL);
        usleep(100000); /* スレッドが動き出してから停止する。 */
        ready();
        idle(NULL);
    }
    /* `fork` した片方が `ready` で停止している間に、もう片方が終了させる。 */
    int child_stops = !strcmp(mode, "child");
    pid_t child = fork();
    if ((child == 0) == child_stops) {
        usleep(100000); /* もう片方が動き出してから停止する。 */
        ready();
        idle(NULL);
    }
    usleep(400000);
    kill(child_stops ? child : getppid(), SIGKILL);
    usleep(300000);
    if (child_stops)
        waitpid(child, NULL, 0);
    return 8;
}
